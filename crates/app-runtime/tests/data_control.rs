//! Public desktop IPC against an actual temporary Windows profile.
#![cfg(windows)]
use memoweave_app_runtime::desktop_root::{DesktopRoot, binary_retention_key, text_retention_key};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_lifecycle::retention::{DAY_MS, RetentionClass, RetentionRegistration};
use memoweave_policy::{Grant, Permission, UseScope};
use memoweave_understanding::{
    ObservationOrigin,
    episodes::{LinkStrength, ObservationInput, TopicBinding},
    work_threads::EpisodeStore,
};
use std::sync::Arc;
#[path = "../../memory/tests/common/mod.rs"]
mod source_fixture;
#[path = "cases/migration_procedures.rs"]
mod migration_procedures;
#[path = "cases/migration_publication.rs"]
mod migration_publication;
#[path = "cases/work_after_migration.rs"]
mod work_after_migration;
#[path = "cases/migration_reports.rs"]
mod migration_reports;
#[path = "cases/migration_semantic.rs"]
mod migration_semantic;
#[path = "cases/migration_settings.rs"]
mod migration_settings;
#[path = "../../execution/tests/common/mod.rs"]
mod execution_fixture;

const SYNTHETIC_DEPENDENT: &str = "dependent-preview-fixture.md";
const SYNTHETIC_ORIGINAL: &[u8] = b"Independently saved fixture original.";
const SYNTHETIC_EXCERPT: &str = "MEM_STALE_REVIEW_TTL 截止2026-11-20";
const SYNTHETIC_TRANSCRIPT: &str = "MEM_INDEPENDENT_REVIEW_TTL 截止2026-11-20";
const EXPIRED_SUMMARY: &str = "NATIVE_TTL_EXPIRED_WORK_SUMMARY";
const INDEPENDENT_SUMMARY: &str = "NATIVE_TTL_INDEPENDENT_WORK_SUMMARY";
const DERIVED_TASK: &str = "NATIVE_TTL_EXCERPT_TASK";
const INDEPENDENT_TASK: &str = "NATIVE_TTL_TRANSCRIPT_TASK";
const DERIVED_INDEX_KEY: &str = "native-ttl-dependent-excerpt";
const INDEPENDENT_INDEX_KEY: &str = "native-ttl-independent-excerpt";
const DERIVED_EXAMPLE: &str = "native-ttl-excerpt-example";
const INDEPENDENT_EXAMPLE: &str = "native-ttl-transcript-example";

#[test]
#[ignore = "seeds a fresh isolated profile for the real desktop retention UI test"]
fn seed_native_retention_profile() {
    seed_native_profile(true);
}

#[test]
#[ignore = "seeds a fresh isolated profile for the real desktop backup UI test"]
fn seed_native_backup_profile() {
    seed_native_profile(false);
}

fn seed_native_profile(include_retention_fixtures: bool) {
    use sha2::{Digest, Sha256};
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let output = native_retention_profile();
    assert!(!output.exists());
    let root = DesktopRoot::open(&output, None).unwrap();
    let policy = root.profile().policy();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy.cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    let fixtures = [
        (
            "settings-search.md",
            "176ac4f472e344c8e191047d01935f717ee9914659296b4d49dc9eefc3212eba",
            60,
        ),
        (
            "safely-drain-node.md",
            "49ccc9b620d5870698f8db549515dbca1cbdaac58dec54794904f6ffbee40cbd",
            3,
        ),
        (SYNTHETIC_DEPENDENT, "", 3),
    ];
    let resource = |name| memoweave_policy::Resource {
        channel: if name == SYNTHETIC_DEPENDENT {
            memoweave_policy::Channel::TextInput
        } else {
            memoweave_policy::Channel::File
        },
        id: format!("public-retention-fixture:{name}"),
    };
    let mut configured = policy.snapshot().unwrap();
    configured.grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: fixtures
            .iter()
            .map(|(name, _, _)| resource(*name))
            .collect(),
        purposes: ["work_memory".into()].into(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    let epochs = policy
        .replace_grants(
            configured.epochs.policy,
            configured.grants,
            "native-retention-ui-fixture",
        )
        .unwrap();
    let sources = Arc::new(seed(&root));
    let storage = root.profile().storage();
    let memory = Arc::new(
        memoweave_memory::MemoryRepository::new(
            storage.module_writer("MEM").unwrap(),
            storage.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let lexical = memoweave_retrieval::FulltextIndex::new(
        storage.module_writer("RET").unwrap(),
        storage.read_view(),
        sources.clone(),
        memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let episodes = EpisodeStore::new(
        storage.module_writer("UND").unwrap(),
        storage.read_view(),
        sources.clone(),
        Arc::new(|_| true),
    );
    let retention = root.profile().retention();
    let now = chrono::Utc::now();
    let short_original_ttl = std::env::var("MEMOWEAVE_NATIVE_PUBLIC_ORIGINAL_TTL_SECS").ok().map(|value| {
        let seconds = value.parse::<i64>().unwrap();
        assert!((1..=120).contains(&seconds));
        seconds * 1000
    });
    let mut parent: Option<EvidenceRef> = None;
    for (name, expected_sha, age_days) in fixtures {
        let synthetic = name == SYNTHETIC_DEPENDENT;
        let bytes = if synthetic {
            SYNTHETIC_ORIGINAL.to_vec()
        } else {
            let path = workspace
                .join("evals/modules/AGT/evidence/work-validation/originals")
                .join(name);
            std::fs::read(path).unwrap()
        };
        let content_sha256 = format!("{:x}", Sha256::digest(&bytes));
        if !synthetic {
            assert_eq!(content_sha256, expected_sha);
        }
        let source = SourceRef {
            device_id: root.profile().identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let observed = TimeMark {
            utc: now - chrono::Duration::days(age_days),
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        };
        let current = TimeMark {
            utc: now,
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        };
        let occurred = OccurrenceTime::Known {
            at: observed.clone(),
        };
        let absent = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        };
        let record = sources
            .accept(
                SourceRecord {
                    schema_version: 1,
                    source: source.clone(),
                    revision: RevisionRef {
                        entity_id: EntityId::new(),
                        revision_id: RevisionId::new(),
                        number: 1,
                    },
                    kind: if synthetic {
                        SourceKind::UserCorrection
                    } else {
                        SourceKind::ImportedDocument
                    },
                    resource: resource(name),
                    display_name: name.into(),
                    mime_type: if synthetic {
                        "text/plain"
                    } else {
                        "text/markdown"
                    }
                    .into(),
                    content_sha256,
                    content_bytes: bytes.len() as u64,
                    time: TemporalContext {
                        occurred: occurred.clone(),
                        captured_at: observed.clone(),
                        received_at: current.clone(),
                        recorded_at: current,
                        valid: None,
                        monotonic: None,
                    },
                    provenance: Some(SourceProvenance {
                        public_source_url: None,
                        license: None,
                        original_time: OccurrenceTime::Unknown {
                            reason: UnknownTimeReason::NotProvided,
                        },
                        simulation_override: Some(occurred),
                    }),
                    purpose: ImportPurpose::Background,
                    use_scope: UseScope::LongTerm,
                    availability: SourceAvailability {
                        raw: Availability::Available,
                        transcript: absent.clone(),
                        excerpt: Availability::Unavailable {
                            reason: UnavailableReason::Pending,
                        },
                        image: absent,
                    },
                    processing: ProcessingState::Received,
                    lifecycle: SourceLifecycle::Active,
                    epochs: epochs.clone(),
                },
                &bytes,
            )
            .unwrap();
        let mut units = vec![ParsedUnit {
            unit: DocumentUnit::Text,
            text: if synthetic {
                SYNTHETIC_EXCERPT.into()
            } else {
                String::from_utf8(bytes).unwrap()
            },
            audio_range: None,
        }];
        if synthetic {
            units.push(ParsedUnit {
                unit: DocumentUnit::TranscriptSegment {
                    segment_zero_based: 0,
                },
                text: SYNTHETIC_TRANSCRIPT.into(),
                audio_range: None,
            });
        }
        let published = sources
            .publish_representation(
                &source,
                &record.revision,
                RepresentationView {
                    source: source.clone(),
                    revision: record.revision.clone(),
                    units,
                    gaps: vec![],
                    audio_layout: synthetic.then_some(AudioLayout {
                        samples_per_channel: 16000,
                        sample_rate: 16000,
                        channels: 1,
                    }),
                    image_layout: None,
                    extensions: if synthetic {
                        vec![RepresentationExtension {
                            namespace: "retention_ui_fixture".into(),
                            schema_version: 1,
                            artifact: TextArtifact::Excerpt,
                            payload: serde_json::json!({"derived":true}),
                            dependencies: vec![parent.clone().unwrap()],
                        }]
                    } else {
                        vec![]
                    },
                },
                false,
            )
            .unwrap();
        if synthetic {
            seed_dependent_memory(&memory, &published, &epochs);
            seed_dependent_work(&episodes, &published, &epochs);
            seed_dependent_tasks(&root, &published, &epochs);
            seed_dependent_report(&root, &published, &epochs);
            if include_retention_fixtures {
                // The retention audit needs synthetic old objects that cannot
                // be exported under the default native procedure authority.
                seed_dependent_procedure_examples(&root, sources.clone(), &published, &epochs);
                seed_dependent_execution_runs(&root, &published, &epochs);
            }
        }
        let reference = EvidenceRef {
            source: source.clone(),
            source_revision: published.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: 16,
            },
        };
        if age_days == 60 {
            parent = Some(reference);
        } else {
            lexical
                .upsert(memoweave_retrieval::IndexRequest {
                    operation: RunId::new(),
                    document_key: if synthetic {
                        DERIVED_INDEX_KEY
                    } else {
                        INDEPENDENT_INDEX_KEY
                    }
                    .into(),
                    reference,
                    project: None,
                    catalog_ids: vec![],
                    use_scope: UseScope::LongTerm,
                    processing_epochs: epochs.clone(),
                })
                .unwrap();
        }
        retention
            .register_batch(
                vec![
                    RetentionRegistration {
                        key: text_retention_key(&source),
                        owner: "ING".into(),
                        class: RetentionClass::WorkText,
                        anchor_ms: observed.utc.timestamp_millis(),
                        explicit_until_ms: None,
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                    RetentionRegistration {
                        key: binary_retention_key(&source),
                        owner: "ING".into(),
                        class: RetentionClass::FixedOriginal,
                        anchor_ms: observed.utc.timestamp_millis(),
                        explicit_until_ms: Some(now.timestamp_millis() + if name == "safely-drain-node.md" {
                            short_original_ttl.unwrap_or(DAY_MS)
                        } else {
                            DAY_MS
                        }),
                        sources: vec![source],
                        derived_keys: vec![],
                    },
                ],
                epochs.clone(),
            )
            .unwrap();
    }
    assert_eq!(settings(&root).source_count, 3);
    assert_eq!(lexical_fixture_docs(&root, DERIVED_INDEX_KEY), 1);
    assert_eq!(lexical_fixture_docs(&root, INDEPENDENT_INDEX_KEY), 1);
    assert_eq!(memory_fixture_facts(&root), (2, 2, 0));
    assert_eq!(work_fixture_summaries(&root), (1, 1));
    assert_eq!(task_fixture_rows(&root, DERIVED_TASK), (1, 1));
    assert_eq!(task_fixture_rows(&root, INDEPENDENT_TASK), (1, 1));
    let retention_fixtures = i64::from(include_retention_fixtures);
    assert_eq!(procedure_fixture_rows(&root, DERIVED_EXAMPLE), retention_fixtures);
    assert_eq!(procedure_fixture_rows(&root, INDEPENDENT_EXAMPLE), retention_fixtures);
    assert_eq!(execution_fixture_rows(&root, "text"), retention_fixtures);
    assert_eq!(execution_fixture_rows(&root, "transcript_segment"), retention_fixtures);
    let report = report_fixture_snapshot(&root);
    assert!(report.contains(SYNTHETIC_EXCERPT) && report.contains(SYNTHETIC_TRANSCRIPT));
}

fn seed_dependent_execution_runs(root: &DesktopRoot, source: &SourceRecord, epochs: &Epochs) {
    use memoweave_execution::{BackendProbe, ExecutionBackend, ExecutionRuntime, ProbeStatus};
    let storage = root.profile().storage();
    let runtime = ExecutionRuntime::new(
        BackendProbe {
            schema_version: 1,
            status: ProbeStatus::Ready,
            backend: Some(execution_fixture::descriptor()),
            gap_codes: vec![],
            fixture_artifact_sha256: Some("b".repeat(64)),
        },
        storage.module_writer("EXE").unwrap(),
        storage.read_view(),
        Arc::new(|_, _| true),
        Arc::new(|_, _| true),
        Arc::new(execution_fixture::now),
        Arc::new(|_, _, _, _| panic!("fixture seeds only prepared execution metadata")),
        Arc::new(|_| {}),
    ).unwrap();
    for (unit, text) in [
        (DocumentUnit::Text, SYNTHETIC_EXCERPT),
        (DocumentUnit::TranscriptSegment { segment_zero_based: 0 }, SYNTHETIC_TRANSCRIPT),
    ] {
        let mut request = execution_fixture::request();
        request.context.epochs = epochs.clone();
        request.scope.epochs = epochs.clone();
        request.context.evidence.push(memoweave_retrieval::SelectedEvidence {
            reference: fixture_text(source, unit, text),
            exact_text: Some(text.into()),
            canonical_group: "native-retention-execution".into(),
            uncertainty: None,
        });
        runtime.prepare(request).unwrap();
    }
}

fn execution_fixture_rows(root: &DesktopRoot, unit_kind: &str) -> i64 {
    root.profile().storage().read_view().query(|db| db.query_row(
        "SELECT count(*) FROM exe_runs WHERE json_extract(metadata_json,'$.dependencies[0].locator.unit.kind')=?1",
        [unit_kind], |row| row.get(0),
    )).unwrap()
}

fn seed_dependent_procedure_examples(
    root: &DesktopRoot,
    sources: Arc<SourceStore>,
    published: &SourceRecord,
    epochs: &Epochs,
) {
    use memoweave_procedures::{ExampleInput, ExampleKind, ExampleRepository, ExampleWitness};
    let now = || TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "UTC".into(),
        uncertainty_ms: 0,
    };
    let occurred = published.time.occurred.clone();
    let storage = root.profile().storage();
    let examples = ExampleRepository::new(
        storage.module_writer("PRC").unwrap(),
        storage.read_view(),
        sources,
        Arc::new(move |input| {
            let logical_instance = match &input.evidence[0].locator {
                EvidenceLocator::Text {
                    unit: DocumentUnit::TranscriptSegment { .. },
                    ..
                } => INDEPENDENT_EXAMPLE,
                _ => DERIVED_EXAMPLE,
            };
            Ok(ExampleWitness {
                logical_instance: logical_instance.into(),
                kind: ExampleKind::TemplateOnly,
                occurred: occurred.clone(),
                native_attempt: None,
            })
        }),
        Arc::new(|_| true),
        Arc::new(now),
    );
    for (unit, text) in [
        (DocumentUnit::Text, SYNTHETIC_EXCERPT),
        (
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            SYNTHETIC_TRANSCRIPT,
        ),
    ] {
        examples
            .record(ExampleInput {
                operation: JobId::new(),
                event_ids: vec![],
                evidence: vec![fixture_text(published, unit, text)],
                parameters: vec![],
                use_scope: UseScope::LongTerm,
                epochs: epochs.clone(),
            })
            .unwrap();
    }
}

fn procedure_fixture_rows(root: &DesktopRoot, logical_instance: &str) -> i64 {
    root.profile()
        .storage()
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT count(*) FROM prc_examples WHERE json_extract(body_json,'$.logical_instance')=?1",
                [logical_instance],
                |row| row.get(0),
            )
        })
        .unwrap()
}

fn seed_dependent_report(root: &DesktopRoot, published: &SourceRecord, epochs: &Epochs) {
    use memoweave_reporting::*;
    use memoweave_storage::{CommandSpec, CompareAndSwap};
    use sha2::{Digest, Sha256};
    let witnesses = [
        (DocumentUnit::Text, SYNTHETIC_EXCERPT),
        (
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            SYNTHETIC_TRANSCRIPT,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (unit, text))| ReportSource {
        id: format!("S{}", index + 1),
        reference: fixture_text(published, unit, text),
        exact_text: Some(text.into()),
        can_play_audio: false,
        can_view_image: false,
    })
    .collect::<Vec<_>>();
    let ast = ReportAst {
        schema_version: 1,
        title: "保留期限隔离测试汇报".into(),
        blocks: witnesses
            .iter()
            .map(|source| ReportBlock::Paragraph {
                text: source.exact_text.clone().unwrap(),
                sources: vec![source.id.clone()],
            })
            .collect(),
        source_index: witnesses
            .iter()
            .map(|source| SourceLabel {
                id: source.id.clone(),
                label: "对应原话".into(),
            })
            .collect(),
    };
    ast.validate().unwrap();
    let id = EntityId::new();
    let revision = RevisionRef {
        entity_id: id,
        revision_id: RevisionId::new(),
        number: 1,
    };
    let basis = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&ast).unwrap()));
    let scope = UseScope::LongTerm;
    let at = published.time.recorded_at.clone();
    let body = ReportBodyVersion {
        revision: revision.clone(),
        basis: basis.clone(),
        ast: ast.clone(),
        check_state: ReportCheckState::NeedsRecheck,
        edited_by_user: false,
        output_notice: true,
        use_scope: scope.clone(),
        dependencies: witnesses
            .iter()
            .map(|source| source.reference.clone())
            .collect(),
        at: at.clone(),
    };
    let basis_row = ReportBasisVersion {
        revision: basis.clone(),
        sheet_sha256: hash.clone(),
        facts: vec![],
        remaining_sources: witnesses,
        recheck_required: true,
        coverage: None,
        generated: GeneratedReport {
            ast,
            claims: vec![],
            calculations: vec![],
            sheet_sha256: hash,
        },
        at,
    };
    let stored =
        serde_json::json!({"id":id,"use_scope":scope,"current":revision,"available_basis":basis,
        "bodies":{"1":body},"bases":{"1":basis_row},"disk":[],"generation":1})
        .to_string();
    let spec = CommandSpec {
        idempotency_key: format!("rpt:native-expiry-fixture:{id}"),
        input_hash: format!("{:x}", Sha256::digest(stored.as_bytes())),
        epochs: epochs.clone(),
        compare_and_swap: vec![CompareAndSwap {
            entity_key: format!("report:{id}"),
            expected_revision: 0,
        }],
    };
    let writer = root.profile().storage().module_writer("RPT").unwrap();
    writer
        .command(
            &spec,
            || Ok(()),
            |tx| {
                tx.execute(
                    "INSERT INTO rpt_documents VALUES(?1,1,?2,?3)",
                    [
                        id.to_string(),
                        serde_json::to_string(&scope).unwrap(),
                        stored,
                    ],
                )?;
                Ok(serde_json::json!(true))
            },
        )
        .unwrap();
}

fn report_fixture_snapshot(root: &DesktopRoot) -> String {
    root.profile()
        .storage()
        .read_view()
        .query(|db| db.query_row("SELECT body_json FROM rpt_documents", [], |row| row.get(0)))
        .unwrap()
}

fn seed_dependent_tasks(root: &DesktopRoot, published: &SourceRecord, epochs: &Epochs) {
    use memoweave_storage::{CommandSpec, CompareAndSwap};
    use memoweave_tasks::{Acceptance, CompletionStandard, Task, TaskRecord, TaskState};
    use sha2::{Digest, Sha256};
    let writer = root.profile().storage().module_writer("TSK").unwrap();
    for (title, unit, text) in [
        (DERIVED_TASK, DocumentUnit::Text, SYNTHETIC_EXCERPT),
        (
            INDEPENDENT_TASK,
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            SYNTHETIC_TRANSCRIPT,
        ),
    ] {
        let id = EntityId::new();
        let record = TaskRecord {
            recorded_at: Some(published.time.recorded_at.clone()),
            task: Task {
                schema_version: 1,
                task_id: id,
                revision: RevisionRef {
                    entity_id: id,
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                title: title.into(),
                project: None,
                requester: None,
                assignee: None,
                explicit_assignment: false,
                acceptance: Acceptance::Unknown,
                state: TaskState::Pending,
                due_original: None,
                due: memoweave_domain::calendar::CalendarResolution::Unknown {
                    reason: "isolated_native_fixture".into(),
                },
                requirements: vec![text.into()],
                dependencies: vec![],
                completion_standard: CompletionStandard::Unspecified,
                outcome_known: false,
                sources: vec![fixture_text(published, unit, text)],
                use_scope: UseScope::LongTerm,
            },
            origins: vec![],
            context_evidence: vec![],
            protected_fields: Default::default(),
            redirected_to: None,
            state_reason: None,
            stage_evidence: vec![],
            reminder_generation: 1,
            snoozed_until: None,
        };
        let body = serde_json::to_string(&record).unwrap();
        let state = serde_json::to_string(&record.task.state).unwrap();
        let spec = CommandSpec {
            idempotency_key: format!("tsk:native-expiry-fixture:{id}"),
            input_hash: format!("{:x}", Sha256::digest(body.as_bytes())),
            epochs: epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("task:{id}"),
                expected_revision: 0,
            }],
        };
        let id_key = id.to_string();
        writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "INSERT INTO tsk_tasks(task_id,current_json,state) VALUES(?1,?2,?3)",
                        [id_key.as_str(), body.as_str(), state.as_str()],
                    )?;
                    tx.execute(
                        "INSERT INTO tsk_task_history VALUES(?1,1,?2)",
                        [id_key.as_str(), body.as_str()],
                    )?;
                    Ok(serde_json::json!(true))
                },
            )
            .unwrap();
    }
}

fn task_fixture_rows(root: &DesktopRoot, title: &str) -> (i64, i64) {
    root.profile().storage().read_view().query(|db| db.query_row(
        "SELECT (SELECT COUNT(*) FROM tsk_tasks WHERE json_extract(current_json,'$.task.title')=?1),
                (SELECT COUNT(*) FROM tsk_task_history WHERE json_extract(record_json,'$.task.title')=?1)",
        [title], |r| Ok((r.get(0)?, r.get(1)?)),
    )).unwrap()
}

fn fixture_text(published: &SourceRecord, unit: DocumentUnit, text: &str) -> EvidenceRef {
    EvidenceRef {
        source: published.source.clone(),
        source_revision: published.revision.clone(),
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}

fn seed_dependent_memory(
    memory: &memoweave_memory::MemoryRepository,
    published: &SourceRecord,
    epochs: &Epochs,
) {
    let proposal = |unit, text: &str| {
        let reference = fixture_text(published, unit, text);
        let mut proposal =
            source_fixture::proposal(reference, text, "2026-11-20", 10, UseScope::LongTerm);
        proposal.epochs = epochs.clone();
        proposal
    };
    let expired = proposal(DocumentUnit::Text, SYNTHETIC_EXCERPT);
    let independent = proposal(
        DocumentUnit::TranscriptSegment {
            segment_zero_based: 0,
        },
        SYNTHETIC_TRANSCRIPT,
    );
    let mut both = expired.clone();
    both.proposal_id = RunId::new();
    both.candidate
        .evidence
        .extend(independent.candidate.evidence.clone());
    both.witnesses.extend(independent.witnesses.clone());
    for fixture in [expired, independent, both] {
        memory
            .confirm_user(fixture, source_fixture::at(10))
            .unwrap();
    }
}

fn seed_dependent_work(episodes: &EpisodeStore, published: &SourceRecord, epochs: &Epochs) {
    let scope = UseScope::LongTerm;
    let cases = [
        (DocumentUnit::Text, SYNTHETIC_EXCERPT, EXPIRED_SUMMARY),
        (
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            SYNTHETIC_TRANSCRIPT,
            INDEPENDENT_SUMMARY,
        ),
    ];
    for (unit, text, summary) in cases {
        let observation = episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: summary.into(),
                evidence: fixture_text(published, unit, text),
                origin: ObservationOrigin::UserConfirmation,
                lane: summary.into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: scope.clone(),
                processing_epochs: epochs.clone(),
            })
            .unwrap();
        episodes
            .summarize(
                JobId::new(),
                observation.episode_id,
                &scope,
                summary.into(),
                "authored-fixture".into(),
                epochs.clone(),
            )
            .unwrap();
    }
}

fn work_fixture_summaries(root: &DesktopRoot) -> (i64, i64) {
    root.profile()
        .storage()
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT (SELECT count(*) FROM und_summary_history WHERE record_json LIKE ?1),
                    (SELECT count(*) FROM und_summary_history WHERE record_json LIKE ?2)",
                [
                    format!("%{EXPIRED_SUMMARY}%"),
                    format!("%{INDEPENDENT_SUMMARY}%"),
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
        })
        .unwrap()
}

fn memory_fixture_facts(root: &DesktopRoot) -> (i64, i64, i64) {
    root.profile().storage().read_view().query(|db| {
        db.query_row(
            "SELECT (SELECT count(*) FROM mem_claim_revisions WHERE witnesses_json LIKE '%MEM_STALE_REVIEW_TTL%'),
                    (SELECT count(*) FROM mem_claim_revisions WHERE witnesses_json LIKE '%MEM_INDEPENDENT_REVIEW_TTL%'),
                    (SELECT count(*) FROM mem_claim_revisions WHERE witnesses_json LIKE '%MEM_INDEPENDENT_REVIEW_TTL%'
                         AND json_extract(revision_json,'$.body.confirmed_by_user')=0)",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
    }).unwrap()
}

fn lexical_fixture_docs(root: &DesktopRoot, key: &str) -> i64 {
    root.profile()
        .storage()
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT count(*) FROM ret_search_documents WHERE document_key=?1",
                [key],
                |row| row.get(0),
            )
        })
        .unwrap()
}

fn native_retention_profile() -> std::path::PathBuf {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let profile =
        std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_NATIVE_RETENTION_PROFILE").unwrap());
    let folder = profile.parent().unwrap().canonicalize().unwrap();
    assert_eq!(folder.parent().unwrap(), workspace.join(".local"));
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("work-text-receipts-")
    );
    assert_eq!(profile.file_name().unwrap(), "profile");
    profile
}

#[test]
#[ignore = "independent audit of the real desktop retention UI test profile"]
fn audit_native_retention_profile() {
    use sha2::{Digest, Sha256};
    let output = native_retention_profile();
    assert!(output.is_dir());
    let root = DesktopRoot::open(&output, None).unwrap();
    let settings = settings(&root);
    assert_eq!(settings.work_days, 30);
    assert_eq!(settings.source_count, 3);
    let find = |label: &str| {
        &settings
            .sources
            .iter()
            .find(|row| row.label.contains(label))
            .unwrap()
            .source
    };
    let old = find("settings-search.md");
    let independent = find("safely-drain-node.md");
    let dependent = find(SYNTHETIC_DEPENDENT);
    let scope = UseScope::LongTerm;
    let sources = seed(&root);
    assert_eq!(
        sources.current(old, &scope).unwrap().availability.excerpt,
        Availability::Unavailable {
            reason: UnavailableReason::Expired
        }
    );
    let expired = sources.view(old, &scope).unwrap();
    assert!(expired.units.is_empty());
    assert!(
        expired
            .gaps
            .iter()
            .any(|gap| gap.reason == UnavailableReason::Expired)
    );
    assert_eq!(sources.view(independent, &scope).unwrap().units.len(), 1);
    assert_eq!(
        sources
            .current(dependent, &scope)
            .unwrap()
            .availability
            .excerpt,
        Availability::Unavailable {
            reason: UnavailableReason::Expired
        }
    );
    let inherited = sources.view(dependent, &scope).unwrap();
    assert_eq!(inherited.units.len(), 1);
    assert_eq!(inherited.units[0].text, SYNTHETIC_TRANSCRIPT);
    assert_eq!(
        sources.display_raw_bytes(dependent, &scope).unwrap(),
        SYNTHETIC_ORIGINAL
    );
    let raw = sources.display_raw_bytes(old, &scope).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(raw)),
        "176ac4f472e344c8e191047d01935f717ee9914659296b4d49dc9eefc3212eba"
    );
    let catalogue = root.profile().retention();
    let due = catalogue.due_source_text_page(None, 32).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(
        catalogue.text_cleanup_receipts(&due).unwrap()[&text_retention_key(old)].len(),
        memoweave_lifecycle::retention::TextCleanupOwner::STEPS.len()
    );
    let command_key = format!(
        "ing:expire-text-dependencies:{}:{}",
        old.idempotency_key(),
        due[0].deadline_ms
    );
    let stored: String = root
        .profile()
        .storage()
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT result_json FROM sto_commands WHERE command_key=?1",
                [command_key],
                |row| row.get(0),
            )
        })
        .unwrap();
    let receipt: DependentTextExpiryReceipt = serde_json::from_str(&stored).unwrap();
    assert_eq!(receipt.affected.len(), 1);
    assert_eq!(receipt.affected[0].source, *dependent);
    assert!(receipt.affected[0].excerpt && !receipt.affected[0].transcript);
    assert_eq!(lexical_fixture_docs(&root, DERIVED_INDEX_KEY), 0);
    assert_eq!(lexical_fixture_docs(&root, INDEPENDENT_INDEX_KEY), 1);
    assert_eq!(memory_fixture_facts(&root), (0, 2, 1));
    assert_eq!(work_fixture_summaries(&root), (0, 1));
    assert_eq!(task_fixture_rows(&root, DERIVED_TASK), (0, 0));
    assert_eq!(task_fixture_rows(&root, INDEPENDENT_TASK), (1, 1));
    assert_eq!(procedure_fixture_rows(&root, DERIVED_EXAMPLE), 0);
    assert_eq!(procedure_fixture_rows(&root, INDEPENDENT_EXAMPLE), 1);
    assert_eq!(execution_fixture_rows(&root, "text"), 0);
    assert_eq!(execution_fixture_rows(&root, "transcript_segment"), 1);
    let report = report_fixture_snapshot(&root);
    assert!(!report.contains(SYNTHETIC_EXCERPT) && report.contains(SYNTHETIC_TRANSCRIPT));
    let stored: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(stored["bodies"].as_object().unwrap().len(), 1);
    assert_eq!(stored["bases"].as_object().unwrap().len(), 1);
    assert_eq!(stored["current"]["number"], 2);
    println!(
        "LIF_NATIVE_AUDIT expired_public_text_removed=true independent_public_text_readable=true old_public_original_sha256_match=true dependent_parsed_text_removed=true independent_fixture_original_kept=true exact_dependency_scope_persisted=true dependent_fulltext_removed=true independent_fulltext_retained=true dependent_mem_copies_remaining=0 independent_mem_reassessed=1 independent_mem_confirmed=1 dependent_work_summary_removed=true independent_summary_kept=true expired_task_current_and_history_removed=true independent_transcript_task_kept=true expired_report_body_and_basis_removed=true independent_report_transcript_kept=true expired_method_example_removed=true independent_transcript_example_kept=true expired_execution_removed=true independent_transcript_execution_kept=true"
    );
}

#[test]
#[ignore = "isolated audit of actual Windows-created managed backups"]
fn audit_native_managed_backup_payload() {
    use memoweave_lifecycle::managed_backup::ManagedBackups;
    use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
    use sha2::{Digest, Sha256};
    let profile_path = native_retention_profile();
    let root = DesktopRoot::open(&profile_path, None).unwrap();
    let document = root
        .profile()
        .protected_document("managed-backups.aead", "LIF-managed-backups-v1")
        .unwrap();
    let store = ManagedBackups::open(
        profile_path.join("managed-backups"),
        document,
        root.profile().retention().clone(),
    ).unwrap();
    let expect_invalid = std::env::var_os("MEMOWEAVE_NATIVE_BACKUPS_EXPECT_INVALIDATED").is_some();
    let expect_expired_originals =
        std::env::var_os("MEMOWEAVE_NATIVE_BACKUPS_EXPECT_EXPIRED_ORIGINALS").is_some();
    let archives = store.list().unwrap();
    assert_eq!(archives.len(), 2);
    let mut registry = MigrationRegistry::default();
    for migration in [
        memoweave_lifecycle::migration(),
        memoweave_lifecycle::portable_migration(),
    ] {
        registry.register(migration).unwrap();
    }
    let fixtures = tempfile::tempdir().unwrap();
    let mut originals = 0;
    let mut staged = 0;
    for archive in &archives {
        let isolated = Storage::open(
            fixtures.path().join(format!("{}.db", archive.backup_id)),
            DatabaseKey::from_bytes([241; 32]),
            &registry,
        )
        .unwrap();
        let operational: i64 = isolated.read_view().query(|db| db.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND (name GLOB 'ing_*' OR name GLOB 'tsk_*' OR name GLOB 'rpt_*')", [], |row| row.get(0),
        )).unwrap();
        assert_eq!(operational, 0);
        let invalid = expect_invalid || (expect_expired_originals && archive.original_count > 0);
        assert_eq!(archive.key_invalidated, invalid);
        let result = store.stage(archive.backup_id, &isolated, || true);
        if invalid {
            assert!(matches!(
                result,
                Err(memoweave_lifecycle::LifecycleError::NotAuthorized)
            ));
            assert_eq!(isolated.memory_seq().unwrap(), 0);
            continue;
        }
        let proof = result.unwrap();
        staged += 1;
        assert_eq!(proof.staged_objects, archive.object_count as u64);
        assert!(proof.staged_objects >= 3);
        let saved = isolated
            .read_view()
            .query(|db| {
                db.query_map("SELECT body FROM lif_imported_originals", [], |row| {
                    row.get::<_, Vec<u8>>(0)
                })
            })
            .unwrap();
        assert_eq!(saved.len(), archive.original_count as usize);
        if !saved.is_empty() {
            assert!(
                saved
                    .iter()
                    .any(|body| format!("{:x}", Sha256::digest(body))
                        == "176ac4f472e344c8e191047d01935f717ee9914659296b4d49dc9eefc3212eba")
            );
        }
        originals += saved.len();
    }
    assert_eq!(originals, if expect_invalid || expect_expired_originals { 0 } else { 3 });
    assert_eq!(staged, if expect_invalid { 0 } else if expect_expired_originals { 1 } else { 2 });
    println!(
        "LIF_NATIVE_BACKUP_AUDIT backups={} staged_backups={staged} authenticated_originals={originals} invalidated={expect_invalid} original_backup_expired={expect_expired_originals} isolated_production_tables=0",
        archives.len()
    );
}

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        },
    )
}
fn seed(root: &DesktopRoot) -> SourceStore {
    SourceStore::new(
        root.profile().storage().module_writer("ING").unwrap(),
        root.profile().storage().read_view(),
        Arc::new(root.profile().blobs().unwrap()),
        Arc::new(|_, _| true),
    )
}
fn settings(root: &DesktopRoot) -> DataControlSettings {
    let DesktopView::DataSettings { settings } =
        ask(root, DesktopAction::GetDataSettings { after: None }).unwrap()
    else {
        panic!("data settings")
    };
    settings
}

#[test]
fn managed_backup_uses_native_confirmation_and_replays_exact_invalidation_after_reopen() {
    use memoweave_app_runtime::profile::{
        LocalProfile, ProfileError,
        migration::{
            MigrationReplayError, MigrationSourceError, PrimaryMigrationSource,
            rebuild_migration_sources, recover_retirement_request, replay_migration_copy,
            request_deletion_replay,
        },
    };
    use memoweave_lifecycle::{DeletionCoordinator, LifecycleError, RecoveryKey, open_backup};
    use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
    use memoweave_sync::primary_migration::{
        ControlFloor, MigrationCheckError, MigrationWatermark, PendingControlCheck,
    };

    let directory = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(directory.path(), None).unwrap();
    let policy = root.profile().policy();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy.cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    let source = source_fixture::source(&seed(&root), "独立备份核对资料", 12, UseScope::LongTerm);
    let resource = seed(&root)
        .current(&source.source, &UseScope::LongTerm)
        .unwrap()
        .resource;
    let mut scope = policy.snapshot().unwrap();
    scope.grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: [resource.clone()].into(),
        purposes: ["work_memory".into()].into(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    let epochs = policy
        .replace_grants(
            scope.epochs.policy,
            scope.grants,
            "native-managed-backup-fixture",
        )
        .unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    root.profile()
        .retention()
        .register_batch(
            vec![
                RetentionRegistration {
                    key: text_retention_key(&source.source),
                    owner: "ING".into(),
                    class: RetentionClass::WorkText,
                    anchor_ms: now,
                    explicit_until_ms: None,
                    sources: vec![source.source.clone()],
                    derived_keys: vec![],
                },
                RetentionRegistration {
                    key: binary_retention_key(&source.source),
                    owner: "ING".into(),
                    class: RetentionClass::FixedOriginal,
                    anchor_ms: now,
                    explicit_until_ms: Some(now + DAY_MS),
                    sources: vec![source.source.clone()],
                    derived_keys: vec![],
                },
            ],
            epochs,
        )
        .unwrap();
    let create = |include_originals: bool| {
        let DesktopView::DataPreview { preview } = ask(
            &root,
            DesktopAction::PreviewManagedBackup { include_originals },
        )
        .unwrap() else {
            panic!("backup preview")
        };
        assert_eq!(
            (preview.source_count, preview.original_count),
            (1, u32::from(include_originals))
        );
        assert!(
            ask(
                &root,
                DesktopAction::GetDataChange {
                    token: preview.token
                }
            )
            .is_err()
        );
        let DesktopView::ManagedBackup { backup } = ask(
            &root,
            DesktopAction::ApplyDataChange {
                token: preview.token,
            },
        )
        .unwrap() else {
            panic!("managed receipt")
        };
        let DesktopView::ManagedBackup { backup: repeated } = ask(
            &root,
            DesktopAction::ApplyDataChange {
                token: preview.token,
            },
        )
        .unwrap() else {
            panic!("managed receipt replay")
        };
        assert_eq!(backup.backup_id, repeated.backup_id);
        assert!(backup.object_count > 0);
        assert_eq!(backup.original_count, u32::from(include_originals));
        backup
    };
    let text = create(false);
    let full = create(true);
    let review = |root: &DesktopRoot, backup: &DataManagedBackup| {
        let before = root.profile().storage().memory_seq().unwrap();
        let DesktopView::BackupRecoveryReview {
            backup_id,
            archive_epochs,
            staged_objects,
            staged_originals,
            status: BackupRecoveryStatus::AwaitingCurrentControl,
        } = ask(
            root,
            DesktopAction::ReviewManagedBackup {
                backup_id: backup.backup_id,
            },
        )
        .unwrap()
        else {
            panic!("a backup review must report the missing current control authority")
        };
        assert_eq!(backup_id, backup.backup_id);
        assert_eq!(staged_objects, u64::from(backup.object_count));
        assert_eq!(staged_originals, u64::from(backup.original_count));
        assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
        archive_epochs
    };
    let text_archive_epochs = review(&root, &text);
    review(&root, &full);
    let envelope = directory
        .path()
        .join("managed-backups")
        .join(format!("backup-{}", full.backup_id))
        .join("envelope.json");
    let authentic = std::fs::read(&envelope).unwrap();
    // The isolated test user retains a copy and its independent recovery key.
    let copied_archive = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(envelope.parent().unwrap()).unwrap() {
        let entry = entry.unwrap();
        assert!(entry.file_type().unwrap().is_file());
        std::fs::copy(entry.path(), copied_archive.path().join(entry.file_name())).unwrap();
    }
    let keys = root
        .profile()
        .protected_document("managed-backups.aead", "LIF-managed-backups-v1")
        .unwrap()
        .read()
        .unwrap()
        .unwrap();
    let keys = zeroize::Zeroizing::new(keys);
    let test_catalog: serde_json::Value = serde_json::from_slice(&keys).unwrap();
    let copy_key = RecoveryKey::from_bytes(
        serde_json::from_value(
            test_catalog["records"][full.backup_id.to_string()]["recovery_key"].clone(),
        )
        .unwrap(),
    );
    let mut damaged: serde_json::Value = serde_json::from_slice(&authentic).unwrap();
    let first = damaged["encrypted_manifest"][0].as_u64().unwrap();
    damaged["encrypted_manifest"][0] = serde_json::json!(first ^ 1);
    std::fs::write(&envelope, serde_json::to_vec(&damaged).unwrap()).unwrap();
    assert_eq!(
        ask(
            &root,
            DesktopAction::ReviewManagedBackup {
                backup_id: full.backup_id,
            }
        )
        .unwrap_err()
        .code,
        "backup_review_unavailable"
    );
    std::fs::write(&envelope, authentic).unwrap();
    review(&root, &full);
    let catalog = directory.path().join("managed-backups.aead");
    let prior = std::fs::read(&catalog).unwrap();
    let before_deletion =
        DeletionCoordinator::durable_checkpoint(&root.profile().storage().read_view()).unwrap();
    assert_eq!(settings(&root).managed_backups.len(), 2);
    let DesktopView::DataPreview { preview } = ask(
        &root,
        DesktopAction::PreviewDataDeletion {
            selection: DataDeletionSelection::Source {
                source: source.source.clone(),
                original_only: true,
            },
        },
    )
    .unwrap() else {
        panic!("binary preview")
    };
    assert_eq!(preview.backup_copies.len(), 1);
    assert_eq!(preview.backup_copies[0].backup_id, full.backup_id);
    assert!(!preview.backup_copies[0].key_invalidated);
    let DesktopView::DataProgress { progress } = ask(
        &root,
        DesktopAction::ApplyDataChange {
            token: preview.token,
        },
    )
    .unwrap() else {
        panic!("binary receipt")
    };
    assert!(progress.backup_copies[0].key_invalidated);
    assert_eq!(progress.pending_backups, 0);
    assert!(
        settings(&root)
            .managed_backups
            .iter()
            .any(|backup| backup.backup_id == text.backup_id && !backup.key_invalidated)
    );
    assert!(matches!(
        PrimaryMigrationSource::open(directory.path()),
        Err(MigrationSourceError::Profile(ProfileError::AlreadyOpen))
    ));
    let old_identity = root.profile().identity().clone();
    let observed_policy = root.profile().policy().control_journal_checkpoint().unwrap();
    let observed_deletion =
        DeletionCoordinator::durable_checkpoint(&root.profile().storage().read_view()).unwrap();
    assert_ne!(observed_deletion.sha256, before_deletion.sha256);
    let observed_seq = root.profile().storage().memory_seq().unwrap();
    drop(root);
    std::fs::write(&catalog, prior).unwrap();

    let journal = directory.path().join("policy.aead");
    let saved_journal = directory.path().join("owned-migration-test-ledger");
    std::fs::rename(&journal, &saved_journal).unwrap();
    assert!(matches!(
        PrimaryMigrationSource::open(directory.path()),
        Err(MigrationSourceError::Profile(ProfileError::ControlRecoveryRequired))
    ));
    assert!(!journal.exists());
    std::fs::rename(&saved_journal, &journal).unwrap();

    let destination_dir = tempfile::tempdir().unwrap();
    let destination = LocalProfile::open(destination_dir.path()).unwrap();
    let dest_seq = destination.storage().memory_seq().unwrap();
    let source_check = PrimaryMigrationSource::open(directory.path()).unwrap();
    assert!(matches!(
        LocalProfile::open(directory.path()),
        Err(ProfileError::AlreadyOpen)
    ));
    assert_eq!(source_check.pin().device, old_identity.device);
    assert_eq!(source_check.pin().owner, old_identity.owner);
    assert!(matches!(
        source_check.archive(full.backup_id),
        Err(MigrationSourceError::BackupUnavailable)
    ));
    let archive = source_check.archive(text.backup_id).unwrap();
    let floor = ControlFloor {
        watermark: MigrationWatermark {
            epochs: observed_policy.epochs.clone(),
            memory_seq: observed_seq,
        },
        policy_generation: observed_policy.generation,
    };
    let challenge = || {
        PendingControlCheck::new(
            source_check.pin().clone(),
            destination.identity().device,
            archive.clone(),
            floor.clone(),
        )
        .unwrap()
    };
    let requested = challenge();
    let proof = source_check.attest(requested.request()).unwrap();
    assert_eq!(
        challenge().verify(&proof).unwrap_err(),
        MigrationCheckError::NotTrusted,
    );
    let checked = requested.verify(&proof).unwrap();
    let checkpoint = checked.checkpoint();
    assert_eq!(archive.backup_id, text.backup_id);
    assert_eq!(archive.watermark.epochs, text_archive_epochs);
    assert_eq!(checkpoint.watermark.epochs, observed_policy.epochs);
    assert_eq!(checkpoint.policy_sha256, observed_policy.sha256);
    assert_eq!(checkpoint.policy_generation, observed_policy.generation);
    assert_eq!(checkpoint.deletion_sha256, observed_deletion.sha256);
    assert_eq!(checkpoint.watermark.epochs.deletion, observed_deletion.deletion_epoch);
    assert_eq!(checkpoint.watermark.memory_seq, observed_seq);
    assert_eq!(destination.storage().memory_seq().unwrap(), dest_seq);
    assert!(!destination.memory_allowed(memoweave_policy::Stage::QueryDisplay));
    println!(
        "SYN_NATIVE_MIGRATION_CHECK source_live_denied=true missing_ledger_denied=true blocked_reopen_during_check=true stale_key_catalog_denied=true replay_denied=true stable_source_and_archive_ids=true archive_deletion={} current_deletion={} current_memory_seq={} destination_commit_delta=0",
        archive.watermark.epochs.deletion, checkpoint.watermark.epochs.deletion, checkpoint.watermark.memory_seq,
    );

    let recovered = open_backup(copied_archive.path(), Some(&copy_key)).unwrap();
    assert_eq!(recovered.manifest().originals.len(), 1);
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_lifecycle::migration()).unwrap();
    registry
        .register(memoweave_lifecycle::portable_migration())
        .unwrap();
    let sandbox_dir = tempfile::tempdir().unwrap();
    let isolation = Storage::open(
        sandbox_dir.path().join("copy.db"),
        DatabaseKey::from_bytes([146; 32]),
        &registry,
    )
    .unwrap();
    let baseline = isolation.memory_seq().unwrap();
    let replay_request = |source: &PrimaryMigrationSource| {
        request_deletion_replay(
            source.pin().clone(),
            destination.identity().device,
            &recovered,
            floor.clone(),
        )
        .unwrap()
    };
    let request = replay_request(&source_check);
    assert!(matches!(
        source_check.attest(request.request()),
        Err(MigrationSourceError::Check(MigrationCheckError::Invalid))
    ));
    let package = source_check
        .attest_deletion_replay(request.request())
        .unwrap();
    assert!(matches!(
        replay_migration_copy(
            replay_request(&source_check),
            package.proof(),
            package.ledger_bytes(),
            package.source_rules(),
            &recovered,
            &isolation,
            || true
        ),
        Err(MigrationReplayError::Check(MigrationCheckError::NotTrusted))
    ));
    let bad_request = replay_request(&source_check);
    let bad_package = source_check
        .attest_deletion_replay(bad_request.request())
        .unwrap();
    assert!(matches!(
        replay_migration_copy(
            bad_request,
            bad_package.proof(),
            &[],
            bad_package.source_rules(),
            &recovered,
            &isolation,
            || true
        ),
        Err(MigrationReplayError::Lifecycle(
            LifecycleError::NotAuthorized
        ))
    ));
    assert_eq!(isolation.memory_seq().unwrap(), baseline);
    let prepared = replay_migration_copy(
        request,
        package.proof(),
        package.ledger_bytes(),
        package.source_rules(),
        &recovered,
        &isolation,
        || true,
    )
    .unwrap();
    let replayed = prepared.replayed();
    assert_eq!(replayed.current_epochs, observed_policy.epochs);
    assert_eq!(replayed.blocked_objects, 0);
    assert_eq!(replayed.blocked_originals, 1);
    assert_eq!(replayed.staged.staged_objects, u64::from(full.object_count));
    assert_eq!(replayed.staged.staged_originals, 0);
    let counts = isolation.read_view().query(|db| db.query_row(
        "SELECT (SELECT count(*) FROM lif_imported_objects), (SELECT count(*) FROM lif_imported_originals)",
        [], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    )).unwrap();
    assert_eq!(counts, (i64::from(full.object_count), 0));
    assert_eq!(isolation.memory_seq().unwrap(), baseline + 1);
    assert_eq!(destination.storage().memory_seq().unwrap(), dest_seq);
    println!(
        "LIF_NATIVE_DELETION_REPLAY detached_originals_before=1 detached_originals_staged=0 independent_text_objects={} wrong_nonce_and_missing_ledger_writes=0 isolated_commit_delta=1 destination_commit_delta=0",
        counts.0,
    );
    drop(source_check);

    let cold = DesktopRoot::open(directory.path(), None).unwrap();
    let records = settings(&cold).managed_backups;
    assert!(
        records
            .iter()
            .any(|backup| backup.backup_id == full.backup_id && backup.key_invalidated)
    );
    assert!(
        records
            .iter()
            .any(|backup| backup.backup_id == text.backup_id && !backup.key_invalidated)
    );
    let DesktopView::DataProgress { progress } = ask(
        &cold,
        DesktopAction::GetDataChange {
            token: preview.token,
        },
    )
    .unwrap() else {
        panic!("durable managed receipt")
    };
    assert_eq!(progress.backup_copies.len(), 1);
    assert!(progress.backup_copies[0].key_invalidated);
    assert_eq!(
        ask(
            &cold,
            DesktopAction::ReviewManagedBackup {
                backup_id: full.backup_id,
            }
        )
        .unwrap_err()
        .code,
        "backup_review_unavailable"
    );
    assert_eq!(review(&cold, &text), text_archive_epochs);
    assert!(
        text_archive_epochs.deletion < cold.profile().policy().snapshot().unwrap().epochs.deletion
    );
    assert_eq!(settings(&cold).source_count, 1);
    println!(
        "LIF_NATIVE_BACKUP_REVIEW authentic_text_and_originals=true corrupted_envelope_denied=true older_text_archive_awaits_current_control=true invalidated_originals_denied=true production_commit_delta=0"
    );
    println!(
        "LIF_ROOT_MANAGED_BACKUP real_archives=2 replay_duplicates=0 original_preview_targets=1 original_backup_key_invalidated=true text_only_backup_retained=true stale_protected_catalog_reconciled_at_reopen=true"
    );

    drop(cold);
    let stale_dir = tempfile::tempdir().unwrap();
    for name in [
        "main.db",
        "profile-header.json",
        "profile-ready.aead",
        "profile-key.dpapi",
        "identity.aead",
        "policy.aead",
    ] {
        std::fs::copy(directory.path().join(name), stale_dir.path().join(name)).unwrap();
    }
    let previous_policy_bytes = std::fs::read(directory.path().join("policy.aead")).unwrap();
    let primary_source = PrimaryMigrationSource::open(directory.path()).unwrap();
    let retirement_request = || {
        let request = replay_request(&primary_source);
        let package = primary_source.attest_deletion_replay(request.request()).unwrap();
        replay_migration_copy(
            request,
            package.proof(),
            package.ledger_bytes(),
            package.source_rules(),
            &recovered,
            &isolation,
            || true,
        )
        .unwrap()
        .request_retirement(&destination)
        .unwrap()
    };
    let handoff = retirement_request();
    let other = retirement_request();
    let source_sequence = handoff
        .request()
        .expected_checkpoint()
        .unwrap()
        .watermark
        .memory_seq;
    assert_eq!(isolation.memory_seq().unwrap(), baseline + 1);
    assert!(matches!(
        primary_source.attest(handoff.request()),
        Err(MigrationSourceError::Check(MigrationCheckError::Invalid))
    ));

    let key =
        memoweave_storage::ProfileKey::load_or_create_dpapi(directory.path(), old_identity.profile)
            .unwrap();
    let anchor = OwnedRetirementAnchor::for_profile(&key);
    std::fs::create_dir(&anchor.path).unwrap();
    assert!(matches!(
        primary_source.retire(handoff.request()),
        Err(MigrationSourceError::Profile(
            ProfileError::ControlRecoveryRequired
        ))
    ));
    assert_ne!(
        std::fs::read(directory.path().join("policy.aead")).unwrap(),
        previous_policy_bytes
    );
    assert!(matches!(
        LocalProfile::open(directory.path()),
        Err(ProfileError::PrimaryRetired)
    ));
    std::fs::remove_dir(&anchor.path).unwrap();

    let stale_copy_before_publication = LocalProfile::open(stale_dir.path()).unwrap();
    assert_eq!(stale_copy_before_publication.identity(), &old_identity);
    assert!(matches!(
        PrimaryMigrationSource::resume_retirement(directory.path(), handoff.request()),
        Err(MigrationSourceError::Profile(ProfileError::AlreadyOpen))
    ));
    drop(stale_copy_before_publication);
    assert!(matches!(
        PrimaryMigrationSource::resume_retirement(directory.path(), other.request()),
        Err(MigrationSourceError::Check(MigrationCheckError::NotTrusted))
    ));
    assert!(!anchor.path.exists());
    let saved_request = handoff.request().clone();
    let destination_identity = destination.identity().clone();
    drop(handoff);
    drop(destination);
    let destination = LocalProfile::open(destination_dir.path()).unwrap();
    assert_eq!(destination.identity(), &destination_identity);
    let handoff = recover_retirement_request(&destination, saved_request.operation()).unwrap();
    assert_eq!(handoff.request(), &saved_request);
    let receipt =
        PrimaryMigrationSource::resume_retirement(directory.path(), handoff.request()).unwrap();
    assert!(anchor.path.is_file());
    assert_eq!(
        PrimaryMigrationSource::resume_retirement(directory.path(), handoff.request()).unwrap(),
        receipt
    );
    let verified = handoff.verify(&receipt).unwrap();
    assert_eq!(
        verified.purpose(),
        memoweave_sync::primary_migration::ControlCheckPurpose::PrimaryRetirement
    );
    assert_eq!(verified.checkpoint().watermark.memory_seq, source_sequence);

    let legacy_storage = Storage::open(
        directory.path().join("main.db"),
        key.database_key().unwrap(),
        &memoweave_app_runtime::schema::registry().unwrap(),
    )
    .unwrap();
    assert!(matches!(
        memoweave_policy::PolicyService::open(
            legacy_storage.module_writer("POL").unwrap(),
            legacy_storage.read_view(),
            key.protected_document(directory.path().join("policy.aead"), "POL-intents")
                .unwrap(),
        ),
        Err(memoweave_policy::PolicyError::InvalidLedger)
    ));
    assert_eq!(legacy_storage.memory_seq().unwrap(), source_sequence);
    drop(legacy_storage);

    for path in [directory.path(), stale_dir.path()] {
        std::fs::write(
            path.join("owned-retirement-child"),
            b"MemoWeave retirement regression",
        )
        .unwrap();
        let database = std::fs::read(path.join("main.db")).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "retired_primary_reopen_child",
                "--ignored",
                "--nocapture",
            ])
            .env("MEMOWEAVE_OWNED_RETIREMENT_CHILD", path)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(
            String::from_utf8_lossy(&child.stdout)
                .contains("SYN_RETIRED_CHILD profile_primary_retired")
        );
        assert_eq!(std::fs::read(path.join("main.db")).unwrap(), database);
    }
    assert_eq!(destination.storage().memory_seq().unwrap(), dest_seq);
    println!(
        "SYN_NATIVE_PRIMARY_RETIREMENT anchor_failure_denied_receipt=true original_terminal_before_anchor=true live_copy_blocks_retry=true different_request_denied=true exact_resume_receipt_stable=true receiver_request_recovered_after_reopen=true legacy_policy_rejected=true child_original_and_copy_denied=2 primary_database_writes=0 destination_commit_delta=0 retired_seq={source_sequence}"
    );
    let grants = [memoweave_app_runtime::profile::memory_resource(), resource]
        .into_iter()
        .map(|resource| Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [resource].into(),
            purposes: ["work_memory".into()].into(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        })
        .collect();
    let stamp = destination.policy().cache_stamp().unwrap();
    destination
        .policy()
        .replace_grants(stamp.epochs.policy, grants, "approved receiver")
        .unwrap();
    let before_rebuild = destination.storage().memory_seq().unwrap();
    let rebuilt = rebuild_migration_sources(
        destination.clone(),
        saved_request.operation(),
        &receipt,
        &recovered,
        || true,
    )
    .unwrap();
    assert_eq!(rebuilt.sources, vec![source.source.clone()]);
    assert_eq!(
        rebuilt.view(&source.source).unwrap().units[0].text,
        "独立备份核对资料"
    );
    assert!(rebuilt.original(&source.source).is_err());
    let query = recovery_query(&destination, "独立备份核对资料");
    let result = rebuilt.search_fulltext(&query).unwrap();
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].reference.source, source.source);
    assert_eq!(destination.storage().memory_seq().unwrap(), before_rebuild);
    println!(
        "ING_NATIVE_REBUILD_DELETED_ORIGINAL source_rebuilt=true original_denied=true operational_commit_delta=0"
    );
}

fn recovery_query(
    profile: &memoweave_app_runtime::profile::LocalProfile,
    text: &str,
) -> memoweave_retrieval::FulltextQuery {
    memoweave_retrieval::FulltextQuery {
        query: memoweave_retrieval::QuerySpec {
            schema_version: 1,
            query_id: RunId::new(),
            revision: 1,
            text: text.into(),
            event_refs: vec![],
            project_hint: None,
            period: None,
            known_at: None,
            use_scope: UseScope::LongTerm,
        },
        processing_epochs: profile.policy().cache_stamp().unwrap().epochs,
        limit: 20,
    }
}

struct OwnedRetirementAnchor {
    path: std::path::PathBuf,
}

impl OwnedRetirementAnchor {
    fn for_profile(key: &memoweave_storage::ProfileKey) -> Self {
        use sha2::{Digest, Sha256};
        use windows::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
        };
        let raw =
            unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }.unwrap();
        let base = unsafe { raw.to_string() };
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        let parent = std::path::PathBuf::from(base.unwrap()).join("MemoWeave/primary-retirements");
        std::fs::create_dir_all(&parent).unwrap();
        let identity = key
            .derive("memoweave/primary-retirement-anchor/v1")
            .unwrap();
        let path = parent.join(format!("{:x}.aead", Sha256::digest(identity.as_slice())));
        assert!(!path.exists());
        Self { path }
    }
}

impl Drop for OwnedRetirementAnchor {
    fn drop(&mut self) {
        if self.path.is_dir() {
            let _ = std::fs::remove_dir(&self.path);
        } else {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[test]
fn migration_rebuilds_permitted_ing_revisions_and_originals_across_cold_open() {
    verify_migration_rebuild(MigrationCheck::Candidate);
}

#[test]
#[ignore = "uses the installed BGE AppContainer component and MEMOWEAVE_BASE_PYTHON"]
fn migration_rebuilds_the_actual_local_semantic_index_and_preserves_authorized_citations() {
    verify_migration_rebuild(MigrationCheck::PublishedSources);
}

#[test]
#[ignore = "publishes a real Windows work archive with the installed local embedding component"]
fn migration_reads_work_records_through_the_normal_desktop_after_publication() {
    verify_migration_rebuild(MigrationCheck::PublishedWork);
}

enum MigrationCheck {
    Candidate,
    PublishedSources,
    PublishedWork,
}

fn verify_migration_rebuild(check: MigrationCheck) {
    let model = (!matches!(check, MigrationCheck::Candidate)).then(migration_semantic::model);
    use memoweave_app_runtime::profile::{LocalProfile, memory_resource, migration::*};
    use memoweave_domain::ports::{
        AccessScope, LifecycleAction, LifecycleArtifacts, LifecycleCommand,
    };
    use memoweave_lifecycle::{
        DeletionCoordinator, ExportPlan, LifecycleSelector, OriginalInput, ParticipantRegistry,
        RecoveryKey, ScopeInventory, SourceMembership, managed_backup::ManagedBackups, open_backup,
    };
    use memoweave_memory::{Entity, EntityKind, MemoryRepository, ProposalKind};
    use memoweave_policy::{Channel, Resource};
    use memoweave_storage::{DatabaseKey, MigrationRegistry, ProfileKey, Storage};
    use memoweave_sync::primary_migration::{ControlFloor, MigrationWatermark};
    use memoweave_tasks::{
        AssignmentBatch, AssignmentEffect, CompletionCoverage, TaskLifecyclePort, TaskRepository,
        TaskState, TaskUserAction, TaskUserCommand, TaskUserIntent, TaskVerificationCommand,
        task_command_confirmation,
    };
    use memoweave_understanding::{
        Contribution, EvidenceLevel, FieldEvidence, WorkEventProposal, WorkStage,
        association::CatalogSnapshot,
        context::{ContextInstant, ContextTracker},
        contributions::{CreationOrigin, Participation},
        episodes::binding_confirmation,
        extraction::{
            ExtractionContext, ExtractionIntent, ExtractionRequest, ExtractionResult,
            RawExtraction, RawTaskMention, validate_extraction,
        },
        lifecycle::UnderstandingLifecycle,
        outcomes::{
            EventLink, EventRelation, OutcomeActivity, OutcomeAuthority, OutcomeCommand,
            OutcomeFacts, OutcomeStore,
        },
        project_reviews::{
            ProjectReviewCommand, ProjectReviewIntent, ProjectReviewStore,
            project_review_confirmation,
        },
    };
    use std::sync::atomic::{AtomicU32, Ordering};

    const RETAINED_TERM: &str = "LoadEntriesFromFile";
    const DELIVERY_ASSIGNMENT: &str = "请你核对交付记录。";
    const ARCHIVED_ASSIGNMENT: &str = "请你汇总复核意见。";
    const INDEPENDENT_ASSIGNMENT: &str = "请你在12月2日前核对转写记录。";
    const TASK_DUE: &str = "12月2日";
    const REVOKED_ASSIGNMENT: &str = "请你检查旧授权资料。";
    const TRANSCRIPT: &str = "independenttrack 独立保存的转写。原截止 2026-12-01，复核截止 2026-12-02。请你在12月2日前核对转写记录。请你汇总复核意见。核对来源。缺少输入文件。";
    const EARLIER_DEADLINE: &str = "2026-12-01";
    const CORRECTED_DEADLINE: &str = "2026-12-02";
    const PUBLIC_WORK_SPEC: &str = include_str!(
        "../../../evals/modules/AGT/evidence/work-validation/originals/settings-search.md"
    );
    let old_dir = tempfile::tempdir().unwrap();
    let old = LocalProfile::open(old_dir.path()).unwrap();
    let sources = Arc::new(SourceStore::new(
        old.storage().module_writer("ING").unwrap(),
        old.storage().read_view(),
        Arc::new(old.blobs().unwrap()),
        Arc::new(|_, _| true),
    ));
    let starting = source_fixture::source(&sources, "模板测试资料", 12, UseScope::LongTerm);
    let template = sources
        .current(&starting.source, &UseScope::LongTerm)
        .unwrap();
    let delivery_action = RunId::new();
    let mut topic = TopicBinding {
        goal_id: EntityId::new(),
        project: None,
        objective: "核对交付记录".into(),
        object_ids: vec![],
        strength: LinkStrength::Explicit,
        evidence: vec![],
    };
    let binding_text = binding_confirmation(&topic);
    let delivery_text = serde_json::json!({
        "action": "confirm_work_stage", "logical_action": delivery_action, "stage": WorkStage::Delivered,
        "actor": null, "object": null, "extent": "this_action_only"
    }).to_string();
    let method_step = migration_procedures::STEP;
    let topic_text =
        format!("{binding_text}\n{delivery_text}\n{DELIVERY_ASSIGNMENT}\n{method_step}");
    let revoked_text = format!("revokedlantern 旧主已经撤权的资料。{REVOKED_ASSIGNMENT}");
    let review_resource = Resource {
        channel: Channel::TextInput,
        id: "rebuild-fixture-project-review".into(),
    };
    let mut fixture: Vec<(SourceRecord, &str, RevisionRef)> = Vec::new();
    for (name, text, witness_index) in [
        ("retained", PUBLIC_WORK_SPEC, None),
        ("revoked", revoked_text.as_str(), None),
        ("expired", "expiredlantern 旧主已经到期的资料", None),
        ("dependent", "correctioncascade 依赖撤权来源的摘录", Some(1)),
        (
            "transitive",
            "correctiondownstream 依赖上一摘录的文字",
            Some(3),
        ),
        (
            "stale-dependent",
            "staledependent 依赖已升级旧主修订的文字",
            Some(0),
        ),
        ("topic", topic_text.as_str(), None),
    ] {
        let mut record = template.clone();
        record.source = SourceRef {
            device_id: old.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        record.revision = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        record.resource = Resource {
            channel: Channel::TextInput,
            id: format!("rebuild-fixture-{name}"),
        };
        record.display_name = name.into();
        record.content_sha256 = memoweave_lifecycle::sha256(text.as_bytes());
        record.content_bytes = text.len() as u64;
        let accepted = sources.accept(record, text.as_bytes()).unwrap();
        let mut representation = RepresentationView {
            source: accepted.source.clone(),
            revision: accepted.revision.clone(),
            units: vec![ParsedUnit {
                unit: DocumentUnit::UserStatement,
                text: text.into(),
                audio_range: None,
            }],
            gaps: vec![],
            audio_layout: None,
            image_layout: None,
            extensions: vec![],
        };
        if let Some(index) = witness_index {
            let witness = &fixture[index].0;
            representation.extensions.push(RepresentationExtension {
                namespace: "fixture.correction".into(),
                schema_version: 1,
                artifact: TextArtifact::Excerpt,
                payload: serde_json::json!({"text": text}),
                dependencies: vec![EvidenceRef {
                    source: witness.source.clone(),
                    source_revision: witness.revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::UserStatement,
                        start_char: 0,
                        end_char: 12,
                    },
                }],
            });
        }
        if name == "dependent" {
            representation.units.push(ParsedUnit {
                unit: DocumentUnit::TranscriptSegment {
                    segment_zero_based: 0,
                },
                text: TRANSCRIPT.into(),
                audio_range: None,
            });
            representation.audio_layout = Some(AudioLayout {
                samples_per_channel: 16_000,
                sample_rate: 16_000,
                channels: 1,
            });
        }
        let parsed = sources
            .publish_representation(&accepted.source, &accepted.revision, representation, false)
            .unwrap();
        let earlier = parsed.revision.clone();
        let latest = if matches!(name, "retained" | "dependent") {
            let view = sources.view(&parsed.source, &UseScope::LongTerm).unwrap();
            sources
                .publish_representation(&parsed.source, &parsed.revision, view, false)
                .unwrap()
        } else {
            parsed
        };
        fixture.push((latest, text, earlier));
    }
    let grants = || {
        std::iter::once(memory_resource())
            .chain(fixture.iter().map(|(record, _, _)| record.resource.clone()))
            .chain(std::iter::once(review_resource.clone()))
            .chain(std::iter::once(template.resource.clone()))
            .map(|resource| Grant {
                id: GrantId::new(),
                permission: Permission::Memory,
                resources: [resource].into(),
                purposes: ["work_memory".into()].into(),
                use_scope: UseScope::LongTerm,
                external_providers: Default::default(),
                expires_at: None,
                revoked: false,
            })
            .collect::<Vec<_>>()
    };
    let old_epochs = old
        .policy()
        .replace_grants(1, grants(), "approved backup source scopes")
        .unwrap();
    let old_memory = Arc::new(
        MemoryRepository::new(
            old.storage().module_writer("MEM").unwrap(),
            old.storage().read_view(),
            sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let project_id = EntityId::new();
    let project = old_memory
        .create_entity(
            Entity {
                id: project_id,
                kind: EntityKind::Project,
                name: "归档项目旧名".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            old_epochs.clone(),
        )
        .unwrap();
    let project = old_memory
        .rename_entity_guarded(
            &project.revision,
            "接管工作项目".into(),
            old_epochs.clone(),
            || true,
        )
        .unwrap();
    let reference = |index: usize, unit: DocumentUnit, text: &str, quote: &str| {
        let start = text[..text.find(quote).unwrap()].chars().count() as u32;
        EvidenceRef {
            source: fixture[index].0.source.clone(),
            source_revision: fixture[index].0.revision.clone(),
            locator: EvidenceLocator::Text {
                unit,
                start_char: start,
                end_char: start + quote.chars().count() as u32,
            },
        }
    };
    let transcript_ref = |quote| {
        let sentence = if quote == EARLIER_DEADLINE {
            "原截止 2026-12-01"
        } else {
            "复核截止 2026-12-02"
        };
        reference(
            3,
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            TRANSCRIPT,
            sentence,
        )
    };
    let make_proposal = |evidence: EvidenceRef, value: &str, predicate: &str, from| {
        let quote = sources
            .resolve(&evidence, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .unwrap();
        let mut proposal =
            source_fixture::proposal(evidence, &quote, value, from, UseScope::LongTerm);
        proposal.candidate.project = Some(project_id);
        proposal.candidate.predicate = predicate.into();
        proposal.epochs = old_epochs.clone();
        proposal
    };
    let confirm = |predicate, evidence, value| {
        old_memory
            .confirm_user(
                make_proposal(evidence, value, predicate, 12),
                source_fixture::at(13),
            )
            .unwrap()
    };
    let first_fact = confirm(
        "confirmed_deadline",
        transcript_ref(EARLIER_DEADLINE),
        EARLIER_DEADLINE,
    );
    let mut processed = make_proposal(
        transcript_ref(CORRECTED_DEADLINE),
        CORRECTED_DEADLINE,
        "confirmed_deadline",
        12,
    );
    processed.kind = ProposalKind::CorrectObservation;
    processed.expected_revision = Some(first_fact.revision.clone());
    let mut historical_support = processed.witnesses[0].clone();
    historical_support.evidence.source_revision = fixture[3].2.clone();
    processed.input_revisions.push(fixture[3].2.clone());
    processed.witnesses.push(historical_support);
    let revised_fact = old_memory
        .confirm_user(processed, source_fixture::at(14))
        .unwrap();
    let mut disputed = make_proposal(
        transcript_ref(EARLIER_DEADLINE),
        EARLIER_DEADLINE,
        "confirmed_deadline",
        12,
    );
    disputed.kind = ProposalKind::Conflict;
    disputed.expected_revision = Some(revised_fact.revision.clone());
    let alternative = old_memory
        .record_conflict(disputed, source_fixture::at(15))
        .unwrap();
    let business = confirm(
        "later_business_change",
        transcript_ref(EARLIER_DEADLINE),
        EARLIER_DEADLINE,
    );
    let later_closed = confirm(
        "later_correction",
        transcript_ref(EARLIER_DEADLINE),
        EARLIER_DEADLINE,
    );
    for (index, predicate, quote) in [
        (1, "revoked_fact", "revokedlantern"),
        (2, "expired_fact", "expiredlantern"),
    ] {
        confirm(
            predicate,
            reference(index, DocumentUnit::UserStatement, fixture[index].1, quote),
            EARLIER_DEADLINE,
        );
    }
    let episodes = Arc::new(EpisodeStore::new(
        old.storage().module_writer("UND").unwrap(),
        old.storage().read_view(),
        sources.clone(),
        Arc::new(|_| true),
    ));
    let reviews = Arc::new(
        ProjectReviewStore::new(
            old.storage().module_writer("UND").unwrap(),
            old.storage().read_view(),
            sources.clone(),
            old_memory.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let known_day = Arc::new(AtomicU32::new(13));
    let outcome_authority: OutcomeAuthority = Arc::new(move |command| {
        Ok(OutcomeFacts {
            activity: if command.logical_action == delivery_action {
                OutcomeActivity::UserConfirmed {
                    stage: WorkStage::Delivered,
                }
            } else {
                OutcomeActivity::TeamResult
            },
            actor: None,
            participation: if command.logical_action == delivery_action {
                Participation::Unknown
            } else {
                Participation::TeamResult
            },
            creator: CreationOrigin::Unknown,
            extent: "来源只证实这一步的结果".into(),
        })
    });
    let outcomes = Arc::new(
        OutcomeStore::new(
            old.storage().module_writer("UND").unwrap(),
            old.storage().read_view(),
            sources.clone(),
            episodes.clone(),
            old_memory.clone(),
            old.identity().owner,
            Arc::new(|_| true),
            outcome_authority.clone(),
            {
                let day = known_day.clone();
                Arc::new(move || source_fixture::at(day.load(Ordering::SeqCst)))
            },
        )
        .with_project_reviews(reviews.clone()),
    );
    let adopt = |item: &str, action, evidence: EvidenceRef, binding, links| {
        let observation = episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: item.into(),
                evidence: evidence.clone(),
                origin: ObservationOrigin::UserConfirmation,
                lane: "migration-outcome".into(),
                topic: binding,
                possible_thread_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: old_epochs.clone(),
            })
            .unwrap();
        let quote = sources
            .resolve(&evidence, &UseScope::LongTerm)
            .unwrap()
            .exact_text;
        outcomes
            .adopt(OutcomeCommand {
                operation: JobId::new(),
                logical_action: action,
                proposal: WorkEventProposal {
                    schema_version: 1,
                    proposal_id: RunId::new(),
                    episode_id: observation.episode_id,
                    thread_id: observation.thread_ids.first().copied(),
                    project: None,
                    actor: None,
                    stage: WorkStage::Mentioned,
                    level: EvidenceLevel::Reported,
                    origin: ObservationOrigin::UserConfirmation,
                    model_generated: false,
                    contribution: Contribution::Unknown,
                    evidence: vec![FieldEvidence {
                        field: "action".into(),
                        reference: evidence,
                        exact_quote: quote,
                    }],
                    claimed_receipt: None,
                    use_scope: UseScope::LongTerm,
                },
                object: None,
                links,
                epochs: old_epochs.clone(),
            })
            .unwrap()
    };
    topic.evidence = vec![reference(
        6,
        DocumentUnit::UserStatement,
        &topic_text,
        &binding_text,
    )];
    let delivery_event = adopt(
        "manual-delivery",
        delivery_action,
        reference(6, DocumentUnit::UserStatement, &topic_text, &delivery_text),
        Some(topic),
        vec![],
    );
    assert_eq!(delivery_event.event.level, EvidenceLevel::UserConfirmed);
    let thread = delivery_event.event.thread_id.unwrap();
    let summary = episodes
        .summarize(
            JobId::new(),
            delivery_event.event.episode_id,
            &UseScope::LongTerm,
            "已由用户确认交付".into(),
            "migration-summary-fixture".into(),
            old_epochs.clone(),
        )
        .unwrap();
    known_day.store(14, Ordering::SeqCst);
    let team_event = adopt(
        "deadline-review",
        RunId::new(),
        transcript_ref(CORRECTED_DEADLINE),
        None,
        vec![EventLink {
            previous: delivery_event.id,
            relation: EventRelation::Feedback,
        }],
    );
    let denied_events = [
        (0, RETAINED_TERM),
        (1, "revokedlantern"),
        (2, "expiredlantern"),
    ]
    .into_iter()
    .map(|(i, quote)| {
        adopt(
            quote,
            RunId::new(),
            reference(i, DocumentUnit::UserStatement, fixture[i].1, quote),
            None,
            vec![],
        )
    })
    .collect::<Vec<_>>();
    let actor = old.identity().owner;
    old_memory
        .create_entity(
            Entity {
                id: actor,
                kind: EntityKind::Person,
                name: "历史任务收件人".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            old_epochs.clone(),
        )
        .unwrap();
    let task_clock = Arc::new(AtomicU32::new(13));
    let tasks = Arc::new(
        TaskRepository::new(
            old.storage().module_writer("TSK").unwrap(),
            old.storage().read_view(),
            sources.clone(),
            old_memory.clone(),
            Arc::new(canonical_links::CanonicalLinks::new(
                old.storage().module_writer("ING").unwrap(),
                old.storage().read_view(),
                sources.clone(),
                duplicates::DuplicateDetector::new(sources.clone(), Arc::new(|_| true)),
                Arc::new(|_| true),
            )),
            Arc::new(|_| true),
        )
        .with_clock({
            let day = task_clock.clone();
            Arc::new(move || source_fixture::at(day.load(Ordering::SeqCst)))
        })
        .with_outcomes(outcomes.clone(), {
            let epochs = old_epochs.clone();
            Arc::new(move || epochs.clone())
        }),
    );
    let assign = |evidence: EvidenceRef, quote: &str, goal: &str, due: &str| {
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary: evidence.clone(),
            use_scope: UseScope::LongTerm,
            context: ExtractionContext {
                current_user: actor,
                speaker: Some(actor),
                listener: Some(actor),
                current_project: None,
                catalog_ids: vec![actor],
                context_evidence: vec![evidence.clone()],
                existing_tasks: vec![],
            },
        };
        let catalog = CatalogSnapshot::read(&old_memory, &[actor]).unwrap();
        let source = sources
            .current(&evidence.source, &UseScope::LongTerm)
            .unwrap();
        let proposals = validate_extraction(
            &request,
            &source,
            quote,
            RawExtraction {
                intent: ExtractionIntent::Assignment,
                tasks: vec![RawTaskMention {
                    quote: quote.into(),
                    goal_quote: goal.into(),
                    assignee_quote: "你".into(),
                    due_quote: due.into(),
                    project_quote: "".into(),
                    condition_quote: "".into(),
                    recipient_quote: "".into(),
                    requirements_quote: "".into(),
                }],
            },
            &catalog,
        )
        .unwrap();
        let receipt = tasks
            .adopt(AssignmentBatch {
                operation: RunId::new(),
                current_user: actor,
                change_binding: None,
                extraction: ExtractionResult {
                    operation_id: request.operation_id,
                    model_identity: "authored-migration-assignment-fixture".into(),
                    input: evidence,
                    proposals,
                    catalog_revisions: catalog.revisions(),
                    processing_epochs: old_epochs.clone(),
                    use_scope: UseScope::LongTerm,
                },
            })
            .unwrap();
        assert_eq!(
            receipt.items[0].effect,
            AssignmentEffect::Created,
            "{quote}: {receipt:?}",
        );
        tasks
            .task(receipt.items[0].task_id.unwrap(), &UseScope::LongTerm)
            .unwrap()
    };
    let delivery_source = reference(
        6,
        DocumentUnit::UserStatement,
        &topic_text,
        DELIVERY_ASSIGNMENT,
    );
    let delivery_task = assign(
        delivery_source.clone(),
        DELIVERY_ASSIGNMENT,
        "核对交付记录",
        "",
    );
    let transcript_assignment = |quote| {
        reference(
            3,
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            TRANSCRIPT,
            quote,
        )
    };
    let old_task = assign(
        transcript_assignment(ARCHIVED_ASSIGNMENT),
        ARCHIVED_ASSIGNMENT,
        "汇总复核意见",
        "",
    );
    let independent_task = assign(
        transcript_assignment(INDEPENDENT_ASSIGNMENT),
        INDEPENDENT_ASSIGNMENT,
        "核对转写记录",
        TASK_DUE,
    );
    let revoked_task = assign(
        reference(
            1,
            DocumentUnit::UserStatement,
            &revoked_text,
            REVOKED_ASSIGNMENT,
        ),
        REVOKED_ASSIGNMENT,
        "检查旧授权资料",
        "",
    );
    task_clock.store(14, Ordering::SeqCst);
    let awaiting = tasks
        .apply_outcome(
            TaskVerificationCommand {
                operation: RunId::new(),
                task: delivery_task.task.revision.clone(),
                event: delivery_event.id,
                binding_evidence: vec![delivery_source.clone()],
                coverage: CompletionCoverage::EntireTask,
                use_scope: UseScope::LongTerm,
                processing_epochs: old_epochs.clone(),
            },
            Arc::new(|_, _, _| true),
        )
        .unwrap();
    assert_eq!(awaiting.state, TaskState::AwaitingAcceptance);
    let intent = ProjectReviewIntent {
        operation: RunId::new(),
        event: delivery_event.id,
        expected_fingerprint: delivery_event.fingerprint.clone(),
        expected_review: None,
        project: Some(project_id),
        use_scope: UseScope::LongTerm,
        epochs: old_epochs.clone(),
        known_at: source_fixture::at(15),
    };
    let review_text = project_review_confirmation(&intent);
    let mut review_record = template.clone();
    review_record.source = SourceRef {
        device_id: old.identity().device,
        stream_id: StreamId::new(),
        sequence: 1,
    };
    review_record.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    review_record.resource = review_resource.clone();
    review_record.display_name = "project-review".into();
    review_record.content_sha256 = memoweave_lifecycle::sha256(review_text.as_bytes());
    review_record.content_bytes = review_text.len() as u64;
    let accepted = sources
        .accept(review_record, review_text.as_bytes())
        .unwrap();
    let reviewed_source = sources
        .publish_representation(
            &accepted.source,
            &accepted.revision,
            RepresentationView {
                source: accepted.source.clone(),
                revision: accepted.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: review_text.clone(),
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
    let review = outcomes
        .correct_project(
            ProjectReviewCommand {
                intent,
                confirmation: EvidenceRef {
                    source: reviewed_source.source.clone(),
                    source_revision: reviewed_source.revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::UserStatement,
                        start_char: 0,
                        end_char: review_text.chars().count() as u32,
                    },
                },
            },
            &|| true,
        )
        .unwrap();
    let report_selection = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    let report_outcomes = Arc::new(
        OutcomeStore::new(
            old.storage().module_writer("UND").unwrap(),
            old.storage().read_view(),
            sources.clone(),
            episodes.clone(),
            old_memory.clone(),
            old.identity().owner,
            {
                let selection = report_selection.clone();
                Arc::new(move |command| selection.lock().unwrap().contains(&command.logical_action))
            },
            outcome_authority,
            Arc::new(|| source_fixture::at(15)),
        )
        .with_project_reviews(reviews),
    );
    let report_seed = migration_reports::seed(
        &old,
        sources.clone(),
        old_memory.clone(),
        report_outcomes,
        &report_selection,
        &old_epochs,
        [&delivery_event, &team_event, &denied_events[1]],
    );
    let transcript_unit = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let (procedure_seed, procedure_port, methods) = migration_procedures::seed(
        &old,
        sources.clone(),
        &old_epochs,
        [
            (
                &team_event,
                reference(3, transcript_unit.clone(), TRANSCRIPT, method_step),
            ),
            (
                &delivery_event,
                reference(6, DocumentUnit::UserStatement, &topic_text, method_step),
            ),
        ],
        reference(
            3,
            transcript_unit,
            TRANSCRIPT,
            migration_procedures::EXCEPTION,
        ),
    );
    let procedure_index_docs: usize = procedure_seed
        .extra_sources
        .iter()
        .map(|proof| {
            let text = sources
                .resolve(proof, &UseScope::LongTerm)
                .unwrap()
                .exact_text
                .unwrap();
            memoweave_retrieval::semantic::text_chunks(&text, 480)
                .unwrap()
                .len()
        })
        .sum();
    let now = chrono::Utc::now().timestamp_millis();
    let retained = &fixture[0].0;
    let mut registration = fixture
        .iter()
        .enumerate()
        .map(|(index, (record, _, _))| RetentionRegistration {
            key: text_retention_key(&record.source),
            owner: "ING".into(),
            class: RetentionClass::WorkText,
            anchor_ms: if index == 2 { now - 2 * DAY_MS } else { now },
            explicit_until_ms: None,
            sources: vec![record.source.clone()],
            derived_keys: vec![],
        })
        .collect::<Vec<_>>();
    registration.extend(
        procedure_seed
            .extra_sources
            .iter()
            .map(|proof| RetentionRegistration {
                key: text_retention_key(&proof.source),
                owner: "ING".into(),
                class: RetentionClass::WorkText,
                anchor_ms: now,
                explicit_until_ms: None,
                sources: vec![proof.source.clone()],
                derived_keys: vec![],
            }),
    );
    registration.push(RetentionRegistration {
        key: text_retention_key(&reviewed_source.source),
        owner: "ING".into(),
        class: RetentionClass::WorkText,
        anchor_ms: now,
        explicit_until_ms: None,
        sources: vec![reviewed_source.source.clone()],
        derived_keys: vec![],
    });
    registration.push(RetentionRegistration {
        key: binary_retention_key(&retained.source),
        owner: "ING".into(),
        class: RetentionClass::FixedOriginal,
        anchor_ms: now,
        explicit_until_ms: Some(now + DAY_MS),
        sources: vec![retained.source.clone()],
        derived_keys: vec![],
    });
    old.retention()
        .register_batch(registration, old_epochs.clone())
        .unwrap();
    let targets = fixture
        .iter()
        .map(|(record, _, _)| record.source.clone())
        .chain(std::iter::once(reviewed_source.source.clone()))
        .chain(
            procedure_seed
                .extra_sources
                .iter()
                .map(|proof| proof.source.clone()),
        )
        .collect::<Vec<_>>();
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Export,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: old_epochs.clone(),
            allowed_sources: targets.clone(),
            purpose: "restore fixture backup".into(),
        },
        targets: targets.clone(),
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let context_boot = BootId::new();
    let understanding = Arc::new(
        UnderstandingLifecycle::new(
            episodes.clone(),
            outcomes.clone(),
            Arc::new(ContextTracker::new(
                sources.clone(),
                old_memory.clone(),
                Arc::new(move || ContextInstant {
                    boot: context_boot,
                    monotonic_ms: 0,
                    wall: source_fixture::at(15),
                }),
                Arc::new(|_| false),
                Arc::new(|_| false),
            )),
        )
        .with_authority(Arc::new(|_| true)),
    );
    assert_eq!(understanding.prepare_export(&command).unwrap(), 10);
    let task_port = Arc::new(TaskLifecyclePort {
        tasks: tasks.clone(),
        gate: Arc::new(|_| true),
    });
    let mut plan = ExportPlan::collect(
        command,
        &[
            sources.clone(),
            old_memory.clone(),
            understanding.clone(),
            task_port.clone(),
            report_seed.store.clone(),
            procedure_port.clone(),
        ],
        old.storage().memory_seq().unwrap(),
        vec![],
        TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        },
        Arc::new(|_| true),
    )
    .unwrap();
    plan.add_original(OriginalInput {
        source: retained.source.clone(),
        revision: retained.revision.clone(),
        bytes: fixture[0].1.as_bytes().to_vec(),
    })
    .unwrap();
    let archive_dir = old.directory().join("managed-backups");
    let catalog = || {
        old.protected_document("managed-backups.aead", "LIF-managed-backups-v1")
            .unwrap()
    };
    let backups =
        ManagedBackups::open(archive_dir.clone(), catalog(), old.retention().clone()).unwrap();
    let saved = backups.create(&plan, || true).unwrap();
    let metadata = zeroize::Zeroizing::new(catalog().read().unwrap().unwrap());
    let catalog_json: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
    let independent_key = RecoveryKey::from_bytes(
        serde_json::from_value(
            catalog_json["records"][saved.backup_id.to_string()]["recovery_key"].clone(),
        )
        .unwrap(),
    );
    let recovered = open_backup(
        &archive_dir.join(format!("backup-{}", saved.backup_id)),
        Some(&independent_key),
    )
    .unwrap();
    assert_eq!(recovered.manifest().objects.len(), 60);
    let later_method = methods
        .change(memoweave_procedures::MethodChange {
            operation: JobId::new(),
            expected: procedure_seed.derived.revision.clone(),
            use_scope: UseScope::LongTerm,
            epochs: old_epochs.clone(),
            action: memoweave_procedures::MethodChangeAction::RequireRevalidation,
        })
        .unwrap();
    let late_report_edit = report_seed.edit_after_backup(&sources, &old_epochs);
    task_clock.store(16, Ordering::SeqCst);
    let cancel = TaskUserIntent {
        operation: RunId::new(),
        actor,
        task: old_task.task.revision.clone(),
        use_scope: UseScope::LongTerm,
        processing_epochs: old_epochs.clone(),
        action: TaskUserAction::Cancel,
    };
    let cancel_source = source_fixture::source(
        &sources,
        &task_command_confirmation(&cancel),
        16,
        UseScope::LongTerm,
    );
    let cancelled = tasks
        .command(
            TaskUserCommand {
                intent: cancel,
                confirmation: cancel_source.clone(),
            },
            Arc::new(|_| true),
        )
        .unwrap();
    assert_eq!(cancelled.state, TaskState::Cancelled);
    old.retention()
        .register_batch(
            vec![RetentionRegistration {
                key: text_retention_key(&cancel_source.source),
                owner: "ING".into(),
                class: RetentionClass::WorkText,
                anchor_ms: now,
                explicit_until_ms: None,
                sources: vec![cancel_source.source.clone()],
                derived_keys: vec![],
            }],
            old_epochs.clone(),
        )
        .unwrap();
    assert_eq!(
        recovered
            .manifest()
            .objects
            .iter()
            .filter(|item| item.kind == memoweave_domain::ports::PortableKind::Claim)
            .count(),
        7
    );
    assert_eq!(recovered.manifest().originals.len(), 1);
    for (previous, kind, from) in [
        (&business, ProposalKind::BusinessChange, 15),
        (&later_closed, ProposalKind::CorrectObservation, 12),
    ] {
        let mut update = make_proposal(
            transcript_ref(CORRECTED_DEADLINE),
            CORRECTED_DEADLINE,
            &previous.body.predicate,
            from,
        );
        update.kind = kind;
        update.expected_revision = Some(previous.revision.clone());
        old_memory
            .confirm_user(update, source_fixture::at(16))
            .unwrap();
    }
    let timeline_query = |predicate: &str, valid, known| {
        let mut query = source_fixture::query(valid, known, UseScope::LongTerm);
        query.project = Some(project_id);
        query.predicate = Some(predicate.into());
        query
    };
    let latest_business = old_memory
        .query(&timeline_query("later_business_change", 17, 17))
        .unwrap();
    assert_eq!(
        latest_business[0].claim.body.fields["deadline"],
        CORRECTED_DEADLINE
    );
    let retained_view = sources.view(&retained.source, &UseScope::LongTerm).unwrap();
    let advanced = sources
        .publish_representation(&retained.source, &retained.revision, retained_view, false)
        .unwrap();
    assert_eq!(advanced.revision.number, retained.revision.number + 1);

    let mut snapshot = old.policy().snapshot().unwrap();
    snapshot
        .grants
        .iter_mut()
        .filter(|grant| grant.resources.contains(&fixture[1].0.resource))
        .for_each(|grant| grant.revoked = true);
    let current = old
        .policy()
        .replace_grants(
            snapshot.epochs.policy,
            snapshot.grants,
            "source-specific revocation",
        )
        .unwrap();
    let inventory = ScopeInventory {
        revision: old.storage().memory_seq().unwrap(),
        epochs: current,
        copies: vec![],
        sources: targets
            .iter()
            .map(|source| SourceMembership {
                source: source.clone(),
                use_scope: Some(UseScope::LongTerm),
                canonical_group: format!("source:{}", source.idempotency_key()),
                event_ids: vec![],
            })
            .collect(),
    };
    let shortened = old
        .retention()
        .preview_shorten(RunId::new(), 1, &inventory)
        .unwrap();
    old.retention()
        .apply_shorten(&shortened, &inventory, &|| true)
        .unwrap();
    assert!(
        !old.retention()
            .allows(&text_retention_key(&fixture[2].0.source))
    );
    let old_key = ProfileKey::load_or_create_dpapi(old_dir.path(), old.identity().profile).unwrap();
    let anchor = OwnedRetirementAnchor::for_profile(&old_key);
    drop(backups);
    drop(report_seed.store);
    drop(methods);
    drop(procedure_port);
    drop(task_port);
    drop(tasks);
    drop(understanding);
    drop(outcomes);
    drop(episodes);
    drop(old_memory);
    drop(sources);
    drop(old);

    let destination_dir = tempfile::tempdir().unwrap();
    let destination = LocalProfile::open(destination_dir.path()).unwrap();
    destination
        .policy()
        .replace_grants(1, grants(), "approved receiving scopes")
        .unwrap();
    let destination_sequence = destination.storage().memory_seq().unwrap();
    let primary = PrimaryMigrationSource::open(old_dir.path()).unwrap();
    let request = || {
        request_deletion_replay(
            primary.pin().clone(),
            destination.identity().device,
            &recovered,
            ControlFloor {
                watermark: MigrationWatermark {
                    epochs: old_epochs.clone(),
                    memory_seq: 0,
                },
                policy_generation: 1,
            },
        )
        .unwrap()
    };
    let pending = request();
    let package = primary.attest_deletion_replay(pending.request()).unwrap();
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_lifecycle::migration()).unwrap();
    registry
        .register(memoweave_lifecycle::portable_migration())
        .unwrap();
    let isolation = Storage::open(
        destination_dir.path().join("quarantine.db"),
        DatabaseKey::from_bytes([202; 32]),
        &registry,
    )
    .unwrap();
    let altered = request();
    let altered_package = primary.attest_deletion_replay(altered.request()).unwrap();
    let mut altered_rules = altered_package.source_rules().to_vec();
    altered_rules[0] ^= 1;
    assert!(matches!(
        replay_migration_copy(
            altered,
            altered_package.proof(),
            altered_package.ledger_bytes(),
            &altered_rules,
            &recovered,
            &isolation,
            || true
        ),
        Err(MigrationReplayError::Check(
            memoweave_sync::primary_migration::MigrationCheckError::NotTrusted
        ))
    ));
    assert_eq!(isolation.memory_seq().unwrap(), 0);
    let prepared = replay_migration_copy(
        pending,
        package.proof(),
        package.ledger_bytes(),
        package.source_rules(),
        &recovered,
        &isolation,
        || true,
    )
    .unwrap();
    let handoff = prepared.request_retirement(&destination).unwrap();
    let operation = handoff.request().operation();
    assert!(
        rebuild_migration_sources(
            destination.clone(),
            operation,
            package.proof(),
            &recovered,
            || true
        )
        .is_err()
    );
    let receipt = primary.retire(handoff.request()).unwrap();
    assert!(anchor.path.is_file());
    let rebuilt =
        rebuild_migration_sources(destination.clone(), operation, &receipt, &recovered, || {
            true
        })
        .unwrap();
    assert_eq!(rebuilt.sources.len(), 9);
    assert!(rebuilt.sources.contains(&retained.source));
    assert_eq!(
        rebuilt.current(&retained.source).unwrap().revision,
        retained.revision
    );
    assert_eq!(
        rebuilt.view(&retained.source).unwrap().units[0].text,
        fixture[0].1
    );
    assert_eq!(
        rebuilt.original(&retained.source).unwrap(),
        fixture[0].1.as_bytes()
    );
    let historical = EvidenceRef {
        source: retained.source.clone(),
        source_revision: fixture[0].2.clone(),
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: fixture[0].1.chars().count() as u32,
        },
    };
    assert_eq!(
        rebuilt.resolve(&historical).unwrap().exact_text.as_deref(),
        Some(fixture[0].1)
    );
    assert!(rebuilt.current(&fixture[1].0.source).is_err());
    assert!(rebuilt.current(&fixture[2].0.source).is_err());
    let dependent_view = rebuilt.view(&fixture[3].0.source).unwrap();
    assert_eq!(dependent_view.units.len(), 1);
    assert_eq!(dependent_view.units[0].text, TRANSCRIPT);
    assert!(dependent_view.extensions.is_empty());
    let transitive_view = rebuilt.view(&fixture[4].0.source).unwrap();
    assert!(transitive_view.units.is_empty() && transitive_view.extensions.is_empty());
    let stale_view = rebuilt.view(&fixture[5].0.source).unwrap();
    assert!(stale_view.units.is_empty() && stale_view.extensions.is_empty());
    let query = recovery_query(&destination, RETAINED_TERM);
    let retrieved = rebuilt.search_fulltext(&query).unwrap();
    assert_eq!(retrieved.hits.len(), 1);
    let hit = &retrieved.hits[0];
    assert_eq!(hit.reference.source, retained.source);
    assert_eq!(hit.reference.source_revision, retained.revision);
    let EvidenceLocator::Text { start_char, .. } = hit.reference.locator else {
        panic!("expected a text citation");
    };
    assert!(start_char > 4096 && hit.exact_text.contains(RETAINED_TERM));
    assert_eq!(
        rebuilt
            .resolve(&hit.reference)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(hit.exact_text.as_str())
    );
    let expected_indexes = memoweave_retrieval::semantic::text_chunks(PUBLIC_WORK_SPEC, 480)
        .unwrap()
        .len()
        + memoweave_retrieval::semantic::text_chunks(&topic_text, 480)
            .unwrap()
            .len()
        + memoweave_retrieval::semantic::text_chunks(&review_text, 480)
            .unwrap()
            .len()
        + 1
        + procedure_index_docs;
    assert_eq!(rebuilt.lexical_documents, expected_indexes);
    assert_eq!(rebuilt.commit_sequence, 1);
    assert_eq!(rebuilt.memory_recovery.claim_revisions, 5);
    assert_eq!(rebuilt.memory_recovery.entities, 1);
    assert_eq!(
        rebuilt.memory_entity(project_id).unwrap().revision,
        project.revision
    );
    let prior = rebuilt
        .query_memory(&timeline_query("confirmed_deadline", 14, 13))
        .unwrap();
    assert_eq!(prior.len(), 1);
    assert_eq!(prior[0].claim.revision, first_fact.revision);
    assert_eq!(prior[0].claim.body.fields["deadline"], EARLIER_DEADLINE);
    assert_eq!(
        prior[0].claim.known_until.as_ref().unwrap().utc,
        source_fixture::at(14).utc
    );
    assert_eq!(prior[0].head_revision, revised_fact.revision);
    let current = rebuilt
        .query_memory(&timeline_query("confirmed_deadline", 17, 17))
        .unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].claim.revision, revised_fact.revision);
    assert_eq!(current[0].claim.body.fields["deadline"], CORRECTED_DEADLINE);
    assert!(current[0].claim.field_states["deadline"].confirmed_by_user);
    let disputed = rebuilt
        .memory_revision(&alternative.revision, true)
        .unwrap();
    assert_eq!(disputed.claim.change, ProposalKind::Conflict);
    assert_eq!(
        disputed.claim.supersedes.as_ref(),
        Some(&revised_fact.revision)
    );
    assert!(!disputed.claim.body.confirmed_by_user);
    let restored_evidence = &current[0].claim.body.evidence[0];
    assert_eq!(
        rebuilt
            .resolve(restored_evidence)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("复核截止 2026-12-02")
    );
    for expected_unavailable in [
        "later_business_change",
        "later_correction",
        "revoked_fact",
        "expired_fact",
    ] {
        assert!(
            rebuilt
                .query_memory(&timeline_query(expected_unavailable, 17, 17))
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        rebuilt
            .query_memory(&timeline_query("later_business_change", 14, 14))
            .unwrap()[0]
            .claim
            .revision,
        business.revision
    );
    let closed = rebuilt
        .memory_revision(&later_closed.revision, true)
        .unwrap();
    assert_eq!(
        closed.claim.known_until.unwrap().utc,
        source_fixture::at(16).utc
    );
    let candidate_sequence = rebuilt.candidate_commit_sequence;
    let memory_sequence = rebuilt.memory_recovery.sequence;
    let understanding_sequence = rebuilt.understanding_recovery.sequence;
    let task_sequence = rebuilt.task_recovery.sequence;
    let report_sequence = rebuilt.report_recovery.sequence;
    let procedure_sequence = rebuilt.procedure_recovery.sequence;
    assert_eq!(memory_sequence - rebuilt.commit_sequence, 1);
    assert_eq!(understanding_sequence - memory_sequence, 1);
    assert_eq!(task_sequence - understanding_sequence, 1);
    assert_eq!(report_sequence - task_sequence, 1);
    assert_eq!(procedure_sequence - report_sequence, 1);
    assert_eq!(
        candidate_sequence - procedure_sequence,
        expected_indexes as u64
    );
    procedure_seed.verify_full(&rebuilt);
    assert!(rebuilt.procedure_revision(&later_method.revision).is_err());
    let stable_report = report_seed.stable.revision.entity_id;
    let late_report = report_seed.late.revision.entity_id;
    assert_eq!(rebuilt.report_recovery.reports, 1);
    assert_eq!(rebuilt.report_recovery.body_versions, 2);
    assert_eq!(rebuilt.report_recovery.basis_versions, 3);
    assert_eq!(rebuilt.report_recovery.original_outputs, 1);
    let restored_report = rebuilt.report(stable_report).unwrap();
    assert_eq!(
        restored_report.current.body.revision,
        report_seed.stable.revision
    );
    assert_eq!(
        memoweave_reporting::ast_hash(&restored_report.current.body.ast).unwrap(),
        memoweave_reporting::ast_hash(&report_seed.stable.ast).unwrap()
    );
    assert_eq!(
        restored_report.current.body.check_state,
        memoweave_reporting::ReportCheckState::VerifiedFromBasis
    );
    assert_eq!(
        restored_report.current.basis.revision,
        report_seed.stable.basis
    );
    assert_eq!(
        restored_report.current.basis.facts[0].event_id,
        team_event.id
    );
    let cited = &restored_report.current.basis.facts[0].sources[0];
    assert_eq!(
        rebuilt.resolve(&cited.reference).unwrap().exact_text,
        cited.exact_text
    );
    assert_eq!(
        restored_report.expected_available_basis,
        report_seed.offered.revision
    );
    let restored_offer = restored_report.available_basis.unwrap();
    assert_eq!(restored_offer.revision, report_seed.offered.revision);
    assert_eq!(
        restored_offer.sheet_sha256,
        report_seed.offered.sheet_sha256
    );
    assert_eq!(restored_offer.facts.len(), 2);
    let restored_output = &restored_report.current.original_outputs[0];
    assert_eq!(restored_output.artifact, report_seed.output.artifact);
    assert_eq!(restored_output.body_revision, report_seed.stable.revision);
    assert_eq!(
        restored_output.sha256,
        memoweave_lifecycle::sha256(&std::fs::read(&report_seed.original).unwrap())
    );
    assert!(
        !destination
            .directory()
            .join(report_seed.original.file_name().unwrap())
            .exists()
    );
    assert!(rebuilt.report(late_report).is_err());
    assert!(rebuilt.report(report_seed.revoked).is_err());
    assert!(rebuilt.report_revision(&late_report_edit).is_err());
    assert_eq!(
        rebuilt
            .report_revision(&report_seed.late.revision)
            .unwrap()
            .body
            .revision,
        report_seed.late.revision
    );
    assert_eq!(
        rebuilt
            .report_available_basis(late_report)
            .unwrap()
            .unwrap()
            .revision,
        report_seed.late.basis
    );
    let page = rebuilt.report_page(None, 16).unwrap();
    assert_eq!(page.reports.len(), 1);
    assert_eq!(page.reports[0].id, stable_report);
    assert_eq!(rebuilt.task_recovery.current_tasks, 2);
    assert_eq!(rebuilt.task_recovery.revisions, 4);
    assert_eq!(rebuilt.task_recovery.aliases, 0);
    let current_task = rebuilt.task(delivery_task.task.task_id).unwrap();
    assert_eq!(current_task.task.revision, awaiting.task);
    assert_eq!(current_task.task.state, TaskState::AwaitingAcceptance);
    assert!(!current_task.task.outcome_known);
    assert_eq!(current_task.stage_evidence[0].event, delivery_event.id);
    assert_eq!(current_task.recorded_at, Some(source_fixture::at(14)));
    assert_eq!(
        rebuilt
            .tasks_for_evidence(std::slice::from_ref(&delivery_source))
            .unwrap()[0]
            .task
            .revision,
        awaiting.task
    );
    assert_eq!(
        rebuilt
            .resolve(&delivery_source)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(DELIVERY_ASSIGNMENT)
    );
    let independent = rebuilt.task(independent_task.task.task_id).unwrap();
    assert_eq!(independent.task.revision, independent_task.task.revision);
    assert_eq!(independent.task.due_original.as_deref(), Some(TASK_DUE));
    assert_eq!(independent.task.state, TaskState::Pending);
    assert!(rebuilt.task(old_task.task.task_id).is_err());
    assert!(rebuilt.task(revoked_task.task.task_id).is_err());
    assert!(
        rebuilt
            .task_revision(&delivery_task.task.revision, false)
            .is_err()
    );
    assert_eq!(
        rebuilt
            .task_revision(&old_task.task.revision, true)
            .unwrap()
            .task
            .state,
        TaskState::Pending
    );
    assert!(rebuilt.task_revision(&cancelled.task, true).is_err());
    for (day, expected, count) in [
        (13, &delivery_task.task.revision, 3),
        (14, &awaiting.task, 3),
        (16, &awaiting.task, 2),
    ] {
        let snapshot = rebuilt
            .task_snapshot(Some(&source_fixture::at(day)))
            .unwrap();
        assert_eq!(snapshot.revisions.len(), count);
        assert!(snapshot.unknown_knowledge_time.is_empty());
        assert!(snapshot.revisions.contains(expected));
        assert_eq!(
            snapshot.revisions.contains(&old_task.task.revision),
            day < 16
        );
    }
    assert_eq!(rebuilt.task_snapshot(None).unwrap().revisions.len(), 2);
    assert_eq!(rebuilt.understanding_recovery.episodes, 2);
    assert_eq!(rebuilt.understanding_recovery.observations, 2);
    assert_eq!(rebuilt.understanding_recovery.threads, 2);
    assert_eq!(rebuilt.understanding_recovery.events, 2);
    let episode = rebuilt
        .work_episode(delivery_event.event.episode_id)
        .unwrap();
    assert_eq!(episode.independent_support_groups, 1);
    assert_eq!(
        episode.record.episode.observations,
        vec![delivery_event.event.evidence[0].reference.clone()]
    );
    assert_eq!(episode.summary.unwrap().revision, summary.revision);
    assert_eq!(
        rebuilt.work_thread(thread).unwrap().thread.episodes,
        vec![delivery_event.event.episode_id]
    );
    let unbound = rebuilt
        .work_thread(team_event.event.thread_id.unwrap())
        .unwrap();
    assert!(unbound.binding.is_none());
    assert_eq!(unbound.thread.episodes, vec![team_event.event.episode_id]);
    let delivered = rebuilt.work_event(delivery_event.id, None).unwrap();
    assert_eq!(delivered.fingerprint, delivery_event.fingerprint);
    assert_eq!(
        delivered.command.operation,
        delivery_event.command.operation
    );
    assert_eq!(delivered.event.stage, WorkStage::Delivered);
    assert_eq!(delivered.event.level, EvidenceLevel::UserConfirmed);
    assert_eq!(delivered.event.project, Some(project_id));
    assert_eq!(delivered.project_review.as_ref(), Some(&review.revision));
    assert_eq!(
        delivered.occurred,
        OccurrenceTime::Known {
            at: source_fixture::at(12)
        }
    );
    assert_eq!(delivered.known_at, source_fixture::at(13));
    assert_eq!(delivered.canonical_groups, delivery_event.canonical_groups);
    assert!(!delivered.adds_independent_support);
    let confirmation = delivered.project_review_confirmation.as_ref().unwrap();
    assert_eq!(
        rebuilt.resolve(confirmation).unwrap().exact_text.as_deref(),
        Some(review_text.as_str())
    );
    assert!(
        rebuilt
            .work_event(delivery_event.id, Some(&source_fixture::at(12)))
            .is_err()
    );
    assert_eq!(
        rebuilt
            .work_event(delivery_event.id, Some(&source_fixture::at(14)))
            .unwrap()
            .event
            .project,
        None
    );
    assert_eq!(
        rebuilt
            .work_event(delivery_event.id, Some(&source_fixture::at(15)))
            .unwrap()
            .event
            .project,
        Some(project_id),
    );
    let period = TimeRange {
        start: source_fixture::at(12),
        end: source_fixture::at(13),
    };
    for (day, count) in [(12, 0), (13, 1), (14, 2)] {
        let visible = rebuilt
            .work_events(Some(&period), &source_fixture::at(day))
            .unwrap();
        assert_eq!(visible.matched.len(), count);
        assert!(visible.unknown_occurrence.is_empty());
    }
    assert_eq!(
        rebuilt
            .work_event(team_event.id, None)
            .unwrap()
            .contribution
            .kind,
        Contribution::TeamOutcome
    );
    assert_eq!(
        rebuilt
            .work_event(team_event.id, None)
            .unwrap()
            .command
            .links[0]
            .previous,
        delivery_event.id
    );
    for denied in &denied_events {
        assert!(rebuilt.work_event(denied.id, None).is_err());
        assert!(rebuilt.work_episode(denied.event.episode_id).is_err());
    }
    assert_eq!(
        destination.storage().memory_seq().unwrap(),
        destination_sequence
    );
    let semantic_witness = model.as_ref().map(|local| {
        assert!(
            rebuilt
                .search_fulltext(&recovery_query(&destination, migration_semantic::QUESTION))
                .unwrap()
                .hits
                .is_empty()
        );
        assert!(rebuilt.rebuild_semantic(local.clone(), || false).is_err());
        let semantic = rebuilt.rebuild_semantic(local.clone(), || true).unwrap();
        assert!(
            semantic.receipt.sources > 0 && semantic.receipt.vectors >= semantic.receipt.documents
        );
        assert_eq!(
            semantic.receipt.candidate_commit_sequence - candidate_sequence,
            semantic.receipt.documents + 2
        );
        let citation = migration_semantic::verify_public(&rebuilt, &semantic, retained);
        assert_eq!(
            rebuilt
                .rebuild_semantic(local.clone(), || true)
                .unwrap()
                .receipt,
            semantic.receipt
        );
        (citation, semantic.receipt)
    });
    drop(rebuilt);
    drop(destination);

    if let Some((local, (_, semantic))) = model.as_ref().zip(semantic_witness.as_ref()) {
        use memoweave_app_runtime::profile::migration::PrimaryMigrationTarget;
        let staged_intent = destination_dir
            .path()
            .join(format!("activation-{operation}.aead"));
        let target = PrimaryMigrationTarget::open(destination_dir.path()).unwrap();
        assert!(LocalProfile::open(destination_dir.path()).is_err());
        let written = staged_intent.clone();
        assert!(
            target
                .prepare_activation(operation, &receipt, &recovered, local.clone(), move || {
                    !written.exists()
                },)
                .is_err()
        );
        assert!(staged_intent.is_file());
        drop(target);
        let target = PrimaryMigrationTarget::open(destination_dir.path()).unwrap();
        let staged = target
            .prepare_activation(operation, &receipt, &recovered, local.clone(), || true)
            .unwrap();
        assert_eq!(staged.base_memory_seq, destination_sequence);
        assert_eq!(staged.restored_sources, 9);
        assert_eq!(staged.semantic_vectors, semantic.vectors);
        assert!(staged.semantic_generation.is_some());
        assert_eq!(staged.retained_artifacts, 8);
        assert_eq!(staged.shadow_epochs.deletion, old_epochs.deletion + 1);
        assert!(staged.shadow_memory_seq > destination_sequence);
        assert_ne!(staged.deletion_sha256, staged.policy_sha256);
        drop(target);
        let target = PrimaryMigrationTarget::open(destination_dir.path()).unwrap();
        assert_eq!(
            target
                .prepare_activation(operation, &receipt, &recovered, local.clone(), || true)
                .unwrap(),
            staged,
        );
        let mut wrong = receipt.clone();
        wrong[0] ^= 1;
        assert!(
            target
                .prepare_activation(operation, &wrong, &recovered, local.clone(), || true)
                .is_err()
        );
        drop(target);
        assert_eq!(
            LocalProfile::open(destination_dir.path())
                .unwrap()
                .storage()
                .memory_seq()
                .unwrap(),
            destination_sequence,
        );
        println!(
            "PRIMARY_ACTIVATION_SHADOW sources={} retained_artifacts={} lexical_documents={} semantic_vectors={} deletion_epoch={} shadow_commits={} custody_verified=true interrupted_intent_resumed=true cold_retry_commit_delta=0 operational_commit_delta=0",
            staged.restored_sources,
            staged.retained_artifacts,
            staged.lexical_documents,
            staged.semantic_vectors,
            staged.shadow_epochs.deletion,
            staged.shadow_memory_seq - staged.base_memory_seq,
        );
        if matches!(check, MigrationCheck::PublishedWork) {
            work_after_migration::verify(work_after_migration::WorkFixture {
                directory: destination_dir.path(),
                preparation: &staged,
                delivery: delivery_event.id,
                independent_event: team_event.id,
                denied_event: denied_events[0].id,
                memory: &revised_fact,
                tasks: [&awaiting.task, &independent_task.task.revision],
                cancelled_task: old_task.task.task_id,
                due_original: TASK_DUE,
                report: &report_seed.stable,
                stale_report: late_report,
                method: &procedure_seed.independent.revision,
                delivery_source: &fixture[6].0,
                transcript: &fixture[3].0.source,
                public_doc: &retained.source,
            });
            return;
        }
    }

    let destination = LocalProfile::open(destination_dir.path()).unwrap();
    let rebuilt =
        rebuild_migration_sources(destination.clone(), operation, &receipt, &recovered, || {
            true
        })
        .unwrap();
    assert_eq!(rebuilt.commit_sequence, 1);
    let expected_cold_sequence = semantic_witness
        .as_ref()
        .map_or(candidate_sequence, |(_, receipt)| {
            receipt.candidate_commit_sequence
        });
    assert_eq!(rebuilt.candidate_commit_sequence, expected_cold_sequence);
    let cold_semantic =
        model
            .as_ref()
            .zip(semantic_witness.as_ref())
            .map(|(local, (citation, receipt))| {
                let semantic = rebuilt.rebuild_semantic(local.clone(), || true).unwrap();
                assert_eq!(&semantic.receipt, receipt);
                assert_eq!(
                    &migration_semantic::verify_public(&rebuilt, &semantic, retained),
                    citation
                );
                semantic
            });
    assert_eq!(rebuilt.memory_recovery.sequence, memory_sequence);
    assert_eq!(rebuilt.task_recovery.sequence, task_sequence);
    assert_eq!(rebuilt.report_recovery.sequence, report_sequence);
    assert_eq!(rebuilt.procedure_recovery.sequence, procedure_sequence);
    procedure_seed.verify_full(&rebuilt);
    assert_eq!(
        rebuilt
            .report(stable_report)
            .unwrap()
            .available_basis
            .unwrap()
            .revision,
        report_seed.offered.revision
    );
    assert_eq!(
        rebuilt
            .task(delivery_task.task.task_id)
            .unwrap()
            .task
            .revision,
        awaiting.task
    );
    assert_eq!(
        rebuilt.understanding_recovery.sequence,
        understanding_sequence
    );
    assert_eq!(
        rebuilt
            .work_event(delivery_event.id, None)
            .unwrap()
            .project_review
            .as_ref(),
        Some(&review.revision)
    );
    assert_eq!(
        rebuilt
            .query_memory(&timeline_query("confirmed_deadline", 17, 17))
            .unwrap()[0]
            .claim
            .revision,
        revised_fact.revision
    );
    assert_eq!(
        rebuilt.memory_entity(project_id).unwrap().revision,
        project.revision
    );
    assert_eq!(rebuilt.lexical_documents, expected_indexes);
    assert_eq!(
        rebuilt.search_fulltext(&query).unwrap().hits[0].reference,
        hit.reference
    );
    let transcript_query = recovery_query(&destination, "independenttrack");
    let transcript = rebuilt.search_fulltext(&transcript_query).unwrap();
    assert_eq!(transcript.hits.len(), 1);
    assert_eq!(transcript.hits[0].reference.source, fixture[3].0.source);
    for term in [
        "revokedlantern",
        "expiredlantern",
        "correctioncascade",
        "correctiondownstream",
        "staledependent",
    ] {
        assert!(
            rebuilt
                .search_fulltext(&recovery_query(&destination, term))
                .unwrap()
                .hits
                .is_empty()
        );
    }
    assert_eq!(
        rebuilt.current(&retained.source).unwrap().revision,
        retained.revision
    );
    assert_eq!(
        rebuilt.original(&retained.source).unwrap(),
        fixture[0].1.as_bytes()
    );
    assert_eq!(
        rebuilt.resolve(&historical).unwrap().exact_text.as_deref(),
        Some(fixture[0].1)
    );
    destination
        .policy()
        .persist_global_stop(memoweave_policy::GlobalStopPreference {
            version: 1,
            blocked: true,
        })
        .unwrap();
    assert!(rebuilt.view(&retained.source).is_err());
    assert!(rebuilt.search_fulltext(&query).is_err());
    if let Some(semantic) = &cold_semantic {
        assert!(semantic.search(migration_semantic::QUESTION, 5).is_err());
    }
    assert!(rebuilt.work_event(delivery_event.id, None).is_err());
    assert!(rebuilt.task_snapshot(None).is_err());
    assert!(rebuilt.report(stable_report).is_err());
    assert!(
        rebuilt
            .query_memory(&timeline_query("confirmed_deadline", 17, 17))
            .is_err()
    );
    destination
        .policy()
        .persist_global_stop(memoweave_policy::GlobalStopPreference {
            version: 2,
            blocked: false,
        })
        .unwrap();
    assert!(rebuilt.view(&retained.source).is_ok());
    assert_eq!(rebuilt.search_fulltext(&query).unwrap().hits.len(), 1);
    let mut snapshot = destination.policy().snapshot().unwrap();
    snapshot.grants.retain(|grant| {
        ![&retained.resource, &fixture[6].0.resource, &review_resource]
            .iter()
            .any(|resource| grant.resources.contains(*resource))
    });
    destination
        .policy()
        .replace_grants(
            snapshot.epochs.policy,
            snapshot.grants,
            "receiving grant revoked",
        )
        .unwrap();
    assert!(rebuilt.view(&retained.source).is_err());
    assert!(rebuilt.original(&retained.source).is_err());
    assert!(rebuilt.search_fulltext(&query).is_err());
    let allowed_semantic = model
        .as_ref()
        .zip(cold_semantic.as_ref())
        .map(|(local, old)| {
            assert!(old.search(migration_semantic::QUESTION, 5).is_err());
            let semantic = rebuilt.rebuild_semantic(local.clone(), || true).unwrap();
            assert_ne!(semantic.receipt.generation, old.receipt.generation);
            let sources = std::iter::once(&fixture[3].0.source)
                .chain(
                    procedure_seed
                        .extra_sources
                        .iter()
                        .map(|reference| &reference.source),
                )
                .collect::<Vec<_>>();
            migration_semantic::verify_subset(&semantic, &sources, Some(&fixture[3].0.source));
            semantic
        });
    assert!(rebuilt.work_event(delivery_event.id, None).is_err());
    assert!(rebuilt.work_thread(thread).is_err());
    assert!(rebuilt.task(delivery_task.task.task_id).is_err());
    assert!(rebuilt.task_revision(&awaiting.task, true).is_err());
    assert!(
        rebuilt
            .procedure_candidate(procedure_seed.unadopted)
            .is_err()
    );
    assert!(
        rebuilt
            .procedure_revision(&procedure_seed.derived.revision)
            .is_err()
    );
    procedure_seed.verify_independent(&rebuilt);
    let still_visible = rebuilt.report(stable_report).unwrap();
    assert_eq!(
        still_visible.current.body.revision,
        report_seed.stable.revision
    );
    assert_eq!(
        still_visible.expected_available_basis,
        report_seed.offered.revision
    );
    assert!(still_visible.available_basis.is_none());
    assert_eq!(
        still_visible.current.original_outputs[0].sha256,
        report_seed.output.sha256
    );
    assert_eq!(
        rebuilt.task_snapshot(None).unwrap().revisions,
        vec![independent.task.revision.clone()]
    );
    assert!(
        rebuilt
            .work_episode(delivery_event.event.episode_id)
            .is_err()
    );
    assert!(
        rebuilt
            .work_event(team_event.id, None)
            .unwrap()
            .command
            .links
            .is_empty()
    );
    let visible = rebuilt
        .work_events(Some(&period), &source_fixture::at(16))
        .unwrap();
    assert_eq!(visible.matched.len(), 1);
    assert_eq!(visible.matched[0].id, team_event.id);
    assert!(
        rebuilt
            .search_fulltext(&recovery_query(&destination, RETAINED_TERM))
            .unwrap()
            .hits
            .is_empty()
    );
    assert_eq!(
        rebuilt
            .search_fulltext(&recovery_query(&destination, "independenttrack"))
            .unwrap()
            .hits
            .len(),
        1
    );
    let local_sources = Arc::new(SourceStore::new(
        destination.storage().module_writer("ING").unwrap(),
        destination.storage().read_view(),
        Arc::new(destination.blobs().unwrap()),
        Arc::new(|_, _| true),
    ));
    let mut local_copy = fixture[3].0.clone();
    local_copy.revision.revision_id = RevisionId::new();
    local_copy.revision.number = 1;
    local_sources
        .accept(local_copy.clone(), fixture[3].1.as_bytes())
        .unwrap();
    let mut participants = ParticipantRegistry::default();
    participants.register(local_sources.clone()).unwrap();
    let policy = destination.policy().clone();
    let lifecycle = DeletionCoordinator::new(
        destination.storage().module_writer("LIF").unwrap(),
        destination.storage().read_view(),
        Arc::new(participants),
        Arc::new(|_, _| true),
        Arc::new(move |command| {
            policy
                .adopt_deletion_epoch(command.scope.epochs.deletion)
                .map(|_| ())
                .map_err(|_| DomainError {
                    code: ErrorCode::Internal,
                    message_key: "receiver.deletion_epoch".into(),
                    trace_id: command.operation_id,
                    retryable: false,
                    field: None,
                })
        }),
    )
    .unwrap();
    let inventory = ScopeInventory {
        revision: destination.storage().memory_seq().unwrap(),
        epochs: destination.policy().cache_stamp().unwrap().epochs,
        sources: vec![SourceMembership {
            source: local_copy.source.clone(),
            use_scope: Some(UseScope::LongTerm),
            canonical_group: format!("source:{}", local_copy.source.idempotency_key()),
            event_ids: vec![],
        }],
        copies: vec![],
    };
    let preview = inventory
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: local_copy.source.clone(),
            },
        )
        .unwrap();
    let confirmed = lifecycle
        .begin(
            &inventory,
            &preview,
            &AccessScope {
                grant_id: GrantId::new(),
                epochs: inventory.epochs.clone(),
                allowed_sources: preview.targets.clone(),
                purpose: "test current receiver deletion".into(),
            },
        )
        .unwrap();
    assert!(confirmed.durable_tombstone && confirmed.runtime_invalidated);
    assert!(
        confirmed
            .receipts
            .iter()
            .any(|receipt| receipt.module_id == "ING" && receipt.complete)
    );
    assert!(
        local_sources
            .current(&local_copy.source, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        rebuilt
            .search_fulltext(&recovery_query(&destination, "independenttrack"))
            .is_err()
    );
    assert!(rebuilt.work_event(team_event.id, None).is_err());
    assert!(rebuilt.task(independent.task.task_id).is_err());
    assert!(rebuilt.report(stable_report).is_err());
    assert!(rebuilt.report_revision(&report_seed.late.revision).is_err());
    if let Some(semantic) = &allowed_semantic {
        assert!(
            semantic
                .search(migration_semantic::TRANSCRIPT_QUESTION, 5)
                .is_err()
        );
    }
    let after_delete = destination.storage().memory_seq().unwrap();
    let restricted =
        rebuild_migration_sources(destination.clone(), operation, &receipt, &recovered, || {
            true
        })
        .unwrap();
    assert!(!restricted.sources.contains(&local_copy.source));
    assert_eq!(restricted.lexical_documents, procedure_index_docs);
    assert_eq!(restricted.memory_recovery.claim_revisions, 0);
    assert_eq!(restricted.understanding_recovery.events, 0);
    assert_eq!(restricted.understanding_recovery.episodes, 0);
    assert_eq!(restricted.task_recovery.revisions, 0);
    assert_eq!(restricted.report_recovery.body_versions, 0);
    assert_eq!(restricted.report_recovery.basis_versions, 0);
    assert!(restricted.report_page(None, 16).unwrap().reports.is_empty());
    assert_eq!(restricted.procedure_recovery.examples, 0);
    assert_eq!(restricted.procedure_recovery.candidates, 0);
    assert_eq!(restricted.procedure_recovery.method_revisions, 2);
    assert_eq!(restricted.procedure_recovery.methods_pending_review, 1);
    procedure_seed.verify_independent(&restricted);
    assert_eq!(
        memoweave_lifecycle::sha256(&std::fs::read(&report_seed.original).unwrap()),
        report_seed.output.sha256
    );
    assert!(restricted.task_snapshot(None).unwrap().revisions.is_empty());
    assert!(restricted.work_event(team_event.id, None).is_err());
    assert!(restricted.memory_entity(project_id).is_err());
    assert!(
        restricted
            .query_memory(&timeline_query("confirmed_deadline", 17, 17))
            .unwrap()
            .is_empty()
    );
    assert!(
        restricted
            .search_fulltext(&recovery_query(&destination, "independenttrack"))
            .unwrap()
            .hits
            .is_empty()
    );
    assert_eq!(destination.storage().memory_seq().unwrap(), after_delete);
    if let Some((local, (citation, initial))) = model.as_ref().zip(semantic_witness.as_ref()) {
        let previous = allowed_semantic.as_ref().unwrap();
        let survivor = restricted.rebuild_semantic(local.clone(), || true).unwrap();
        assert_ne!(survivor.receipt.generation, previous.receipt.generation);
        let sources = procedure_seed
            .extra_sources
            .iter()
            .map(|reference| &reference.source)
            .collect::<Vec<_>>();
        migration_semantic::verify_subset(&survivor, &sources, None);
        assert_eq!(destination.storage().memory_seq().unwrap(), after_delete);
        println!(
            "RET_NATIVE_MIGRATION_SEMANTIC local_model=bge-small-zh-v1.5 initial_sources={} initial_documents={} initial_vectors={} after_grant_removal_vectors={} after_deletion_vectors={} citation_locator={:?} lexical_hits=0 cold_retry_commit_delta=0 query_commit_delta=0 paused_search_denied=true old_generation_read_denied=true independent_transcript_searchable=true operational_commit_delta=0",
            initial.sources,
            initial.documents,
            initial.vectors,
            previous.receipt.vectors,
            survivor.receipt.vectors,
            citation.locator,
        );
    }
    if let Some(local) = &model {
        use memoweave_app_runtime::profile::migration::PrimaryMigrationTarget;
        drop(cold_semantic);
        drop(allowed_semantic);
        drop(rebuilt);
        drop(restricted);
        drop(local_sources);
        drop(lifecycle);
        drop(destination);
        let target = PrimaryMigrationTarget::open(destination_dir.path()).unwrap();
        let rebased = target
            .prepare_activation(operation, &receipt, &recovered, local.clone(), || true)
            .unwrap();
        assert_eq!(rebased.base_memory_seq, after_delete);
        assert_eq!(
            rebased.shadow_epochs.deletion,
            confirmed.applied_epochs.deletion + 1
        );
        assert_eq!(rebased.lexical_documents, procedure_index_docs);
        assert_eq!(rebased.semantic_vectors, 4);
        drop(target);
        let profile = LocalProfile::open(destination_dir.path()).unwrap();
        assert_eq!(profile.storage().memory_seq().unwrap(), after_delete);
        println!(
            "PRIMARY_ACTIVATION_RECHECK amended_receiver_control_sealed=true prior_scope_rebuilt=true retained_semantic_vectors={}",
            rebased.semantic_vectors
        );
        let mut current = profile.policy().snapshot().unwrap();
        let restored_grant = grants().into_iter().find(|grant| grant.resources.contains(&retained.resource)).unwrap();
        current.grants.push(restored_grant);
        let fresh_epochs = profile
            .policy()
            .replace_grants(current.epochs.policy, current.grants, "allow independently retained public file")
            .unwrap();
        let existing_blob = profile.blobs().unwrap().put(
            SourceRef { device_id: profile.identity().device, stream_id: StreamId::new(), sequence: 1 },
            fresh_epochs,
            "local-original",
            migration_publication::EXISTING_ORIGINAL,
        ).unwrap();
        drop(profile);
        assert!(PrimaryMigrationTarget::publish_activation(destination_dir.path(), &rebased, || true).is_err());
        let target = PrimaryMigrationTarget::open(destination_dir.path()).unwrap();
        let selected = target.prepare_activation(operation, &receipt, &recovered, local.clone(), || true).unwrap();
        assert!(selected.semantic_vectors > rebased.semantic_vectors);
        drop(target);
        migration_publication::verify(migration_publication::Witness {
            directory: destination_dir.path(),
            receipt: &selected,
            previous: &rebased,
            old_primary: old_dir.path(),
            retained,
            independent: &procedure_seed.extra_sources[0].source,
            withdrawn: &fixture[3].0.source,
            original: PUBLIC_WORK_SPEC.as_bytes(),
            existing_blob: &existing_blob,
            term: RETAINED_TERM,
        });
    } else {
        destination
            .policy()
            .adopt_deletion_epoch(confirmed.applied_epochs.deletion + 1)
            .unwrap();
        assert!(
            rebuild_migration_sources(destination.clone(), operation, &receipt, &recovered, || {
                true
            })
            .is_err()
        );
    }
    println!(
        "RET_NATIVE_MIGRATION_REBUILD archived_sources=11 archived_revisions=24 indexed_documents={expected_indexes} public_work_spec_citation_start={start_char} current_and_cold_citations_exact=true revoked_expired_and_dependent_hits=0 stale_witness_hits=0 independent_transcript_hits=1 cold_retry_commit_delta=0 receiver_stop_and_revoke_close_results=true committed_receiver_deletion_filters_rebuild=true unmatched_receiver_deletion_checked={} operational_commit_delta=0",
        model.is_none(),
    );
    println!(
        "MEM_NATIVE_MIGRATION_REBUILD archived_claim_revisions=7 restored_claim_revisions=5 restored_entities=1 confirmed_current_and_historical_ids_preserved=true conflict_remains_unconfirmed=true current_witness_per_field_suffices=true per_field_original_verified=true old_revoked_expired_claims=0 after_backup_business_winner_blocks_older=true signed_later_correction_closes_period=true receiver_deletion_withdraws_memory=true cold_retry_commit_delta=0 operational_commit_delta=0"
    );
    println!(
        "UND_NATIVE_MIGRATION_REBUILD archived_episodes=5 archived_events=5 restored_episodes=2 restored_events=2 restored_threads=2 restored_summary=1 occurrence_and_known_time_separate=true historical_and_current_project_review=true exact_confirmation_resolves=true stale_revoked_and_expired_events=0 linked_event_hidden_after_revoke=true unrelated_event_still_visible=true receiver_deletion_withdraws_timeline=true cold_retry_commit_delta=0 operational_commit_delta=0"
    );
    println!(
        "TSK_NATIVE_MIGRATION_REBUILD archived_task_revisions=5 restored_task_revisions=4 current_tasks=2 origin_quote_exact=true original_due_and_stage_evidence_preserved=true historical_as_known_preserved=true after_backup_cancel_blocks_previous_pending=true old_revoked_task_hidden=true receiver_revoke_keeps_independent_task=true receiver_delete_withdraws_tasks=true cold_retry_commit_delta=0 operational_commit_delta=0"
    );
    println!(
        "RPT_NATIVE_MIGRATION_REBUILD archived_report_objects=4 current_reports=1 recovered_body_versions=2 preserved_bases=3 original_disk_receipts=1 original_file_unchanged=true output_not_installed=true offered_basis_restored_separately=true revoking_offer_keeps_independent_body=true after_backup_edit_keeps_only_historical_body=true old_revoked_report_hidden=true receiver_delete_withdraws_report_and_history=true cold_retry_commit_delta=0 operational_commit_delta=0"
    );
    println!(
        "PRC_NATIVE_MIGRATION_REBUILD archived_examples=3 recovered_candidates=2 visible_unadopted_candidates=1 archived_method_revisions=4 pending_review=1 confirmation_source_preserved=true after_backup_revision_blocks_old_head=true receiver_revoke_withdraws_derived_history=true receiver_deletion_preserves_independent_method=true cold_retry_commit_delta=0 operational_commit_delta=0"
    );
}

#[test]
#[ignore = "child of the native primary retirement regression"]
fn retired_primary_reopen_child() {
    let directory =
        std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_OWNED_RETIREMENT_CHILD").unwrap());
    assert_eq!(
        std::fs::read(directory.join("owned-retirement-child")).unwrap(),
        b"MemoWeave retirement regression",
    );
    let host = memoweave_app_runtime::desktop_root::startup(
        [
            "--profile".to_string(),
            directory.to_str().unwrap().to_string(),
        ],
        None,
    );
    let request = |action| {
        dispatch(
            host.as_ref(),
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action,
            },
        )
    };
    let DesktopView::Status { status } = request(DesktopAction::GetStatus {}).unwrap() else {
        panic!("runtime startup status")
    };
    assert!(!status.core_ready && !status.memory_ready && !status.chat_ready);
    assert!(status.sources.is_empty());
    let error = request(DesktopAction::GetDataSettings { after: None }).unwrap_err();
    assert_eq!(error.code, "profile_primary_retired");
    println!("SYN_RETIRED_CHILD {}", error.code);
}

#[test]
fn cold_profile_rejects_old_content_with_newer_or_missing_control_records() {
    let directory = tempfile::tempdir().unwrap();
    let snapshots = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(directory.path(), None).unwrap();
    let source = source_fixture::source(
        &seed(&root),
        "authored stale content witness",
        12,
        UseScope::LongTerm,
    );
    let policy = root.profile().policy();
    let before = policy.cache_stamp().unwrap();
    let archived = root.profile().storage().create_snapshot(snapshots.path(), || {
        if policy.cache_is_current(&before) {
            Ok(())
        } else {
            Err(memoweave_storage::StorageError::Conflict)
        }
    }).unwrap();
    root.profile().storage().verify_snapshot(&archived).unwrap();
    let DesktopView::DataPreview { preview } = ask(
        &root,
        DesktopAction::PreviewDataDeletion {
            selection: DataDeletionSelection::Source {
                source: source.source.clone(),
                original_only: false,
            },
        },
    ).unwrap() else {
        panic!("confirmed selection required");
    };
    let DesktopView::DataProgress { progress } = ask(
        &root,
        DesktopAction::ApplyDataChange { token: preview.token },
    ).unwrap() else {
        panic!("durable deletion required");
    };
    assert!(progress.read_restricted && progress.local_cleanup_complete);
    let after = policy.cache_stamp().unwrap().epochs;
    assert!(after.deletion > before.epochs.deletion);
    drop(root);

    let stale_copy = |name| {
        let path = snapshots.path().join(name);
        std::fs::create_dir(&path).unwrap();
        for name in ["profile-header.json", "profile-key.dpapi", "identity.aead", "profile-ready.aead"] {
            std::fs::copy(directory.path().join(name), path.join(name)).unwrap();
        }
        std::fs::copy(&archived.path, path.join("main.db")).unwrap();
        path
    };
    let refused = |path: &std::path::Path| {
        let host = memoweave_app_runtime::desktop_root::startup(
            ["--profile".to_owned(), path.to_str().unwrap().to_owned()],
            None,
        );
        let request = |action| {
            dispatch(host.as_ref(), "main", "tauri://localhost", &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action,
            })
        };
        let DesktopView::Status { status } = request(DesktopAction::GetStatus {}).unwrap() else {
            panic!("desktop startup status required");
        };
        assert!(!status.core_ready && !status.memory_ready && !status.chat_ready);
        assert!(status.sources.is_empty() && status.detail.contains("控制记录"));
        let failure = request(DesktopAction::GetDataSettings { after: None }).unwrap_err();
        assert_eq!(failure.code, "profile_control_recovery_required");
    };
    let stale = stale_copy("older-content-with-current-control");
    let stale_control = stale.join("policy.aead");
    let current_control = directory.path().join("policy.aead");
    std::fs::copy(&current_control, &stale_control).unwrap();
    refused(&stale);
    assert_eq!(std::fs::read(&stale_control).unwrap(), std::fs::read(&current_control).unwrap());

    // Independently test an old, previously initialized database with its
    // protected control records absent. It must not recreate them from SQL.
    let missing = stale_copy("older-content-without-current-control");
    refused(&missing);
    assert!(!missing.join("policy.aead").exists());

    let cold = DesktopRoot::open(directory.path(), None).unwrap();
    assert_eq!(cold.profile().policy().cache_stamp().unwrap().epochs, after);
    let settings = settings(&cold);
    assert_eq!(settings.source_count, 0);
    assert!(settings.recent_deletions.iter().any(|row| row.token == preview.token && row.read_restricted));
    println!(
        "LIF_ROOT_STALE_CONTENT SQLCipher_snapshot_verified=true archive_deletion={} current_deletion={} stale_database_new_control=refused stale_database_missing_control=refused shadow_control_file_written=false current_pair_reopened=true current_sources=0 retained_deletion_receipt=true",
        before.epochs.deletion, after.deletion,
    );
}

#[test]
fn user_delete_preview_rechecks_catalog_and_cold_launch_reads_committed_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let store = seed(&root);
    let target =
        crate::source_fixture::source(&store, "authored deletion witness", 12, UseScope::LongTerm);
    let select = || DesktopAction::PreviewDataDeletion {
        selection: DataDeletionSelection::Source {
            source: target.source.clone(),
            original_only: false,
        },
    };
    let DesktopView::DataPreview { preview } = ask(&root, select()).unwrap() else {
        panic!("delete preview")
    };
    assert_eq!(preview.source_count, 1);
    assert!(settings(&root).recent_deletions.is_empty());
    assert!(!preview.remote_inventory_available);
    assert!(!preview.samples[0].label.contains("虚构确认语句"));
    let other =
        crate::source_fixture::source(&store, "authored unrelated work", 12, UseScope::LongTerm);
    let policy = root.profile().policy();
    let snapshot = policy.snapshot().unwrap();
    policy
        .replace_grants(
            snapshot.epochs.policy,
            snapshot.grants,
            "controlled-policy-change-after-review",
        )
        .unwrap();
    let stale = ask(
        &root,
        DesktopAction::ApplyDataChange {
            token: preview.token,
        },
    )
    .unwrap_err();
    assert_eq!(stale.code, "data_scope_changed");
    assert!(settings(&root).recent_deletions.is_empty());
    let DesktopView::DataPreview { preview } = ask(&root, select()).unwrap() else {
        panic!("delete preview")
    };
    crate::source_fixture::source(
        &store,
        "unrelated committed catalog change after second preview",
        12,
        UseScope::LongTerm,
    );
    let DesktopView::DataProgress { progress } = ask(
        &root,
        DesktopAction::ApplyDataChange {
            token: preview.token,
        },
    )
    .unwrap() else {
        panic!("delete result")
    };
    assert!(progress.read_restricted);
    let rows = settings(&root).sources;
    assert!(rows.iter().any(|row| row.source == other.source));
    if progress.local_cleanup_complete {
        assert!(!rows.iter().any(|row| row.source == target.source));
    }
    drop(store);
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let DesktopView::DataSettings { settings } =
        ask(&root, DesktopAction::GetDataSettings { after: None }).unwrap()
    else {
        panic!("data settings")
    };
    assert!(
        settings
            .recent_deletions
            .iter()
            .any(|row| row.token == preview.token && row.read_restricted)
    );
    let DesktopView::DataProgress { progress } = ask(
        &root,
        DesktopAction::GetDataChange {
            token: preview.token,
        },
    )
    .unwrap() else {
        panic!("delete status")
    };
    assert!(progress.read_restricted);
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
}

#[test]
fn user_retention_preview_is_read_only_and_cleanup_resumes_with_work_memory() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    let seeded = Arc::new(seed(&root));
    let expired_text = "留存期限测试，旧记录截止 2026-11-20";
    let current_text = "独立核对，新记录截止 2026-11-20";
    let witness = crate::source_fixture::source(&seeded, expired_text, 12, UseScope::LongTerm);
    let current = crate::source_fixture::source(&seeded, current_text, 12, UseScope::LongTerm);
    let policy = root.profile().policy();
    let mut scope = policy.snapshot().unwrap();
    let resources = [&witness, &current]
        .into_iter()
        .map(|e| {
            seeded
                .current(&e.source, &UseScope::LongTerm)
                .unwrap()
                .resource
        })
        .collect();
    scope.grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources,
        purposes: ["work_memory".into()].into(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    let epochs = policy
        .replace_grants(
            scope.epochs.policy,
            scope.grants,
            "authorized-retention-test-fixtures",
        )
        .unwrap();
    let retention = root.profile().retention();
    let key = text_retention_key(&witness.source);
    let raw_key = binary_retention_key(&witness.source);
    let now = chrono::Utc::now().timestamp_millis();
    retention
        .register_batch(
            vec![
                RetentionRegistration {
                    key: key.clone(),
                    owner: "ING".into(),
                    class: RetentionClass::WorkText,
                    anchor_ms: now - 60 * DAY_MS,
                    explicit_until_ms: None,
                    sources: vec![witness.source.clone()],
                    derived_keys: vec![],
                },
                RetentionRegistration {
                    key: text_retention_key(&current.source),
                    owner: "ING".into(),
                    class: RetentionClass::WorkText,
                    anchor_ms: now,
                    explicit_until_ms: None,
                    sources: vec![current.source.clone()],
                    derived_keys: vec![],
                },
                RetentionRegistration {
                    key: raw_key.clone(),
                    owner: "ING".into(),
                    class: RetentionClass::FixedOriginal,
                    anchor_ms: now - 60 * DAY_MS,
                    explicit_until_ms: Some(now + DAY_MS),
                    sources: vec![witness.source.clone()],
                    derived_keys: vec![],
                },
            ],
            epochs,
        )
        .unwrap();
    let database = root.profile().storage();
    let memory = Arc::new(
        memoweave_memory::MemoryRepository::new(
            database.module_writer("MEM").unwrap(),
            database.read_view(),
            seeded.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let mut joint = source_fixture::proposal(
        witness.clone(),
        expired_text,
        "2026-11-20",
        12,
        UseScope::LongTerm,
    );
    let only_expired = memory
        .confirm_user(joint.clone(), source_fixture::at(12))
        .unwrap();
    joint.proposal_id = RunId::new();
    joint.candidate.evidence.push(current.clone());
    let independent = source_fixture::proposal(
        current.clone(),
        current_text,
        "2026-11-20",
        12,
        UseScope::LongTerm,
    );
    joint.witnesses.extend(independent.witnesses);
    joint.input_revisions.push(current.source_revision.clone());
    let shared = memory.confirm_user(joint, source_fixture::at(12)).unwrap();
    let episodes = EpisodeStore::new(
        database.module_writer("UND").unwrap(),
        database.read_view(),
        seeded.clone(),
        Arc::new(|_| true),
    );
    let observation = episodes
        .ingest(ObservationInput {
            operation_id: JobId::new(),
            producer_item: "independent-retention-observation".into(),
            evidence: current.clone(),
            origin: ObservationOrigin::UserConfirmation,
            lane: "desktop-retention-verify".into(),
            topic: Some(TopicBinding {
                goal_id: EntityId::new(),
                project: None,
                objective: "仅由过期材料提出的工作目标".into(),
                object_ids: vec![],
                strength: LinkStrength::Possible,
                evidence: vec![witness.clone()],
            }),
            possible_thread_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: root.profile().policy().cache_stamp().unwrap().epochs,
        })
        .unwrap();
    episodes
        .summarize(
            JobId::new(),
            observation.episode_id,
            &UseScope::LongTerm,
            "派生说明依赖旧记录".into(),
            "authored-fixture".into(),
            root.profile().policy().cache_stamp().unwrap().epochs,
        )
        .unwrap();
    let lexical = memoweave_retrieval::FulltextIndex::new(
        database.module_writer("RET").unwrap(),
        database.read_view(),
        seeded.clone(),
        memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    lexical
        .upsert(memoweave_retrieval::IndexRequest {
            operation: RunId::new(),
            document_key: "root-expiry-witness".into(),
            reference: witness.clone(),
            project: None,
            catalog_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: root.profile().policy().cache_stamp().unwrap().epochs,
        })
        .unwrap();
    let search_doc: (i64, i64) = database.read_view().query(|db| db.query_row(
        "SELECT rowid,(SELECT count(*) FROM ret_exact_terms t WHERE t.document_key=d.document_key) FROM ret_search_documents d WHERE document_key='root-expiry-witness'",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    )).unwrap();
    assert!(search_doc.1 > 0);
    let DesktopView::DataPreview { preview: stale } =
        ask(&root, DesktopAction::PreviewWorkRetention { work_days: 30 }).unwrap()
    else {
        panic!("retention preview before inventory change");
    };
    source_fixture::source(
        &seeded,
        "new inventory entry after preview",
        13,
        UseScope::LongTerm,
    );
    for _ in 0..2 {
        let failure =
            ask(&root, DesktopAction::ApplyDataChange { token: stale.token }).unwrap_err();
        assert_eq!(failure.code, "data_scope_changed");
    }
    assert!(matches!(
        ask(&root, DesktopAction::DiscardDataPreview { token: stale.token }),
        Ok(DesktopView::DataPreviewDiscarded { token }) if token == stale.token
    ));
    assert_eq!(settings(&root).work_days, 180);
    println!(
        "LIF_ROOT_STALE_RETENTION_PREVIEW rejected_replays=2 discardable=true unchanged_policy_days=180"
    );
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: policy.cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    assert!(
        !root
            .profile()
            .memory_allowed(memoweave_policy::Stage::QueryDisplay)
    );
    assert!(matches!(
        retention.register(
            RetentionRegistration {
                key: "work:reject-while-memory-disabled".into(),
                owner: "MEM".into(),
                class: RetentionClass::WorkRecord,
                anchor_ms: now,
                explicit_until_ms: None,
                sources: vec![current.source.clone()],
                derived_keys: vec![],
            },
            policy.cache_stamp().unwrap().epochs
        ),
        Err(memoweave_lifecycle::LifecycleError::NotAuthorized)
    ));
    let DesktopView::DataPreview { preview } =
        ask(&root, DesktopAction::PreviewWorkRetention { work_days: 30 }).unwrap()
    else {
        panic!("retention preview")
    };
    assert_eq!(
        (
            preview.current_work_days,
            preview.next_work_days,
            preview.due_records
        ),
        (180, Some(30), 1)
    );
    assert!(retention.allows(&key));
    assert!(
        episodes
            .episode(observation.episode_id, &UseScope::LongTerm)
            .unwrap()
            .summary
            .is_some()
    );
    assert!(
        memory
            .read_fact(&shared.revision, &UseScope::LongTerm, false)
            .is_ok()
    );
    assert!(
        ask(
            &root,
            DesktopAction::GetDataChange {
                token: preview.token
            }
        )
        .is_err()
    );
    let DesktopView::DataProgress { progress } = ask(
        &root,
        DesktopAction::ApplyDataChange {
            token: preview.token,
        },
    )
    .unwrap() else {
        panic!("retention result")
    };
    assert_eq!(progress.work_days, 30);
    assert!(progress.read_restricted && !progress.local_cleanup_complete);
    assert!(!progress.remote_inventory_available);
    assert!(!retention.allows(&key));
    assert_eq!(settings(&root).recent_retentions[0].token, preview.token);
    let waiting = std::time::Instant::now();
    loop {
        let DesktopView::DataProgress { progress } = ask(
            &root,
            DesktopAction::GetDataChange {
                token: preview.token,
            },
        )
        .unwrap() else {
            panic!("paused retention status")
        };
        assert!(
            progress
                .completed_local
                .iter()
                .all(|owner| matches!(owner.as_str(), "ING" | "RET"))
        );
        if progress.completed_local == ["ING", "RET"] {
            break;
        }
        assert!(waiting.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let direct_memory_rows: i64 = database
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT COUNT(*) FROM mem_claim_revisions WHERE claim_id=?1 OR claim_id=?2",
                [
                    only_expired.revision.entity_id.to_string(),
                    shared.revision.entity_id.to_string(),
                ],
                |row| row.get(0),
            )
        })
        .unwrap();
    assert_eq!(direct_memory_rows, 2);
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy.cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    assert!(
        root.profile()
            .memory_allowed(memoweave_policy::Stage::QueryDisplay)
    );
    let start = std::time::Instant::now();
    let source_id = witness.source_revision.entity_id.to_string();
    let replacement = loop {
        let DesktopView::DataProgress { progress } = ask(
            &root,
            DesktopAction::GetDataChange {
                token: preview.token,
            },
        )
        .unwrap() else {
            panic!("retention progress")
        };
        let nonempty:i64 = root.profile().storage().read_view().query(|db| db.query_row(
            "SELECT count(*) FROM ing_revisions WHERE source_id=?1 AND json_array_length(view_json,'$.units')>0",
            [&source_id], |row| row.get(0),
        )).unwrap();
        let lexical_remaining: i64 = database.read_view().query(|db| db.query_row(
            "SELECT (SELECT count(*) FROM ret_fulltext WHERE rowid=?1) + (SELECT count(*) FROM ret_exact_terms WHERE document_key='root-expiry-witness') + (SELECT count(*) FROM ret_search_documents WHERE rowid=?1)",
            [search_doc.0], |row| row.get(0),
        )).unwrap();
        if nonempty == 0
            && lexical_remaining == 0
            && progress.completed_local == ["ING", "RET", "MEM", "UND", "TSK", "RPT", "PRC", "IDN", "EXE"]
            && let Ok(head) = memory.head_revision(shared.revision.entity_id, &UseScope::LongTerm)
            && head.number == shared.revision.number + 1
        {
            break memory
                .read_fact(&head, &UseScope::LongTerm, false)
                .unwrap()
                .claim;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "retention sweep incomplete, receipts={:?}, indexed_rows={lexical_remaining}, source_revisions={nonempty}",
            progress.completed_local,
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let observed_ms = start.elapsed().as_millis();
    assert_eq!(replacement.body.evidence, vec![current.clone()]);
    assert!(!replacement.body.confirmed_by_user);
    assert!(
        memory
            .read_fact(&shared.revision, &UseScope::LongTerm, true)
            .is_err()
    );
    assert!(
        memory
            .head_revision(only_expired.revision.entity_id, &UseScope::LongTerm)
            .is_err()
    );
    assert!(retention.allows(&raw_key));
    assert_eq!(
        seeded
            .display_raw_bytes(&witness.source, &UseScope::LongTerm)
            .unwrap(),
        expired_text.as_bytes()
    );
    let episode = episodes
        .episode(observation.episode_id, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(episode.record.episode.observations, vec![current]);
    assert!(episode.summary.is_none());
    let remaining: i64 = database.read_view().query(|db| db.query_row(
        "SELECT (SELECT count(*) FROM und_summary_history WHERE episode_id=?1) +
                (SELECT count(*) FROM und_observations WHERE episode_id=?1 AND json_type(record_json,'$.input.topic')='object') +
                (SELECT count(*) FROM und_observation_history WHERE json_extract(record_json,'$.episode_id')=?1 AND json_type(record_json,'$.input.topic')='object')",
        [observation.episode_id.to_string()], |r| r.get(0),
    )).unwrap();
    assert_eq!(remaining, 0);
    let DesktopView::DataProgress { progress } = ask(
        &root,
        DesktopAction::GetDataChange {
            token: preview.token,
        },
    )
    .unwrap() else {
        panic!("retention status")
    };
    assert!(progress.local_cleanup_complete && progress.pending.is_empty());
    assert_eq!(
        progress.completed_local,
        ["ING", "RET", "MEM", "UND", "TSK", "RPT", "PRC", "IDN", "EXE"]
    );
    let due = retention.due_source_text_page(None, 32).unwrap();
    let recorded = retention.text_cleanup_receipts(&due).unwrap();
    drop(episodes);
    drop(lexical);
    drop(memory);
    drop(seeded);
    drop(root);
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(
        reopened
            .profile()
            .retention()
            .text_cleanup_receipts(&due)
            .unwrap(),
        recorded
    );
    let cold_settings = settings(&reopened);
    assert_eq!(cold_settings.recent_retentions.len(), 1);
    assert_eq!(cold_settings.recent_retentions[0].token, preview.token);
    assert!(cold_settings.recent_deletions.is_empty());
    let before = reopened.profile().storage().memory_seq().unwrap();
    for result in [
        DesktopAction::GetDataChange {
            token: preview.token,
        },
        DesktopAction::ApplyDataChange {
            token: preview.token,
        },
    ] {
        let DesktopView::DataProgress { progress } = ask(&reopened, result).unwrap() else {
            panic!("durable retention status")
        };
        assert_eq!(progress.token, preview.token);
        assert_eq!(progress.work_days, 30);
        assert_eq!(
            progress.completed_local,
            ["ING", "RET", "MEM", "UND", "TSK", "RPT", "PRC", "IDN", "EXE"]
        );
        assert!(progress.local_cleanup_complete && progress.pending.is_empty());
    }
    assert_eq!(reopened.profile().storage().memory_seq().unwrap(), before);
    assert_eq!(
        ask(
            &reopened,
            DesktopAction::DiscardDataPreview {
                token: preview.token
            }
        )
        .unwrap_err()
        .code,
        "data_change_started"
    );
    assert!(
        ask(
            &reopened,
            DesktopAction::GetDataChange { token: stale.token }
        )
        .is_err()
    );
    println!(
        "LIF_ROOT_TEXT_EXPIRY confirmed_policy_days=30 actual_ing_removed=true actual_ret_lexical_removed=true actual_mem_removed=2 actual_mem_replaced=1 actual_und_removed=true local_receipts=6 receipts_cold_reopen=true exact_history_cold_reopen=true replay_writes=0 raw_preserved=true other_cleanup_pending=true memory_off_source_cleanup=true memory_off_reassessment_deferred=true memory_on_auto_resume=true resume_observed_ms={observed_ms}",
    );
}
