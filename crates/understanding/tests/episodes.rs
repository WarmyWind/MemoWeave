use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::{BlobStore, CommandSpec, MigrationRegistry, ProfileKey, Storage};
use memoweave_understanding::{episodes::*, work_threads::*, *};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    work: EpisodeStore,
    allowed: Arc<AtomicBool>,
}
impl Setup {
    fn new(path: &Path) -> Self {
        Self::with_text_gate(path, Arc::new(|_| true))
    }
    fn with_text_gate(path: &Path, gate: SourceTextRetentionGate) -> Self {
        let mut registry = MigrationRegistry::default();
        registry.register(memoweave_ingestion::migration()).unwrap();
        registry
            .register(memoweave_understanding::work_threads::migration())
            .unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(120), [120; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let sources = Arc::new(
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
                Arc::new(|_, _| true),
            )
            .with_text_retention_gate(gate),
        );
        let allowed = Arc::new(AtomicBool::new(true));
        let live = allowed.clone();
        let work = EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(move |_| live.load(Ordering::Acquire)),
        );
        Self {
            db,
            sources,
            work,
            allowed,
        }
    }
    fn source(
        &self,
        text: &str,
        kind: SourceKind,
        stream: StreamId,
        sequence: u64,
        seconds: i64,
        scope: UseScope,
    ) -> EvidenceRef {
        let at = TimeMark {
            utc: chrono::DateTime::parse_from_rfc3339("2026-10-12T02:00:00Z")
                .unwrap()
                .to_utc()
                + chrono::Duration::seconds(seconds),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let (channel, unit) = match kind {
            SourceKind::Microphone => (
                Channel::Microphone,
                DocumentUnit::TranscriptSegment {
                    segment_zero_based: 0,
                },
            ),
            SourceKind::Screen => (
                Channel::Window,
                DocumentUnit::OcrLine { line_zero_based: 0 },
            ),
            SourceKind::UserCorrection => (Channel::TextInput, DocumentUnit::UserStatement),
            _ => (Channel::File, DocumentUnit::Text),
        };
        let raw = if kind == SourceKind::Microphone {
            vec![0u8; 128000]
        } else {
            text.as_bytes().to_vec()
        };
        let record = SourceRecord {
            schema_version: 1,
            source: SourceRef {
                device_id: serde_json::from_value(serde_json::json!(
                    "11e621ec-264f-43af-9068-365231d0dcd2"
                ))
                .unwrap(),
                stream_id: stream,
                sequence,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: kind.clone(),
            resource: Resource {
                channel,
                id: format!("explicit-fixture-{kind:?}"),
            },
            display_name: "分组逻辑夹具，不是ASR或真实屏幕质量数据".into(),
            mime_type: if kind == SourceKind::Microphone {
                "audio/x-pcm-f32le"
            } else {
                "text/plain"
            }
            .into(),
            content_sha256: format!("{:x}", Sha256::digest(&raw)),
            content_bytes: raw.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at.clone() },
                captured_at: at.clone(),
                received_at: at.clone(),
                recorded_at: at,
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
                raw: Availability::Available,
                transcript: Availability::Available,
                excerpt: Availability::Available,
                image: Availability::Available,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs(),
        };
        let received = self.sources.accept(record, &raw).unwrap();
        let audio = (kind == SourceKind::Microphone).then_some(EvidenceLocator::Audio {
            start_sample: 0,
            end_sample: 16000,
            sample_rate: 16000,
            channel: 0,
        });
        let view = RepresentationView {
            source: received.source.clone(),
            revision: received.revision.clone(),
            units: vec![ParsedUnit {
                unit: unit.clone(),
                text: text.into(),
                audio_range: audio,
            }],
            gaps: vec![],
            audio_layout: (kind == SourceKind::Microphone).then_some(AudioLayout {
                samples_per_channel: 32000,
                sample_rate: 16000,
                channels: 1,
            }),
            image_layout: None,
            extensions: vec![],
        };
        let parsed = self
            .sources
            .publish_representation(&received.source, &received.revision, view, false)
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
    fn topic(&self, goal: EntityId, scope: UseScope) -> TopicBinding {
        let mut topic = TopicBinding {
            goal_id: goal,
            project: Some(EntityId::new()),
            objective: "灯塔预算核对".into(),
            object_ids: vec![],
            strength: LinkStrength::Explicit,
            evidence: vec![],
        };
        let witness = self.source(
            &binding_confirmation(&topic),
            SourceKind::UserCorrection,
            StreamId::new(),
            1,
            0,
            scope,
        );
        topic.evidence.push(witness);
        topic
    }
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn input(
    evidence: EvidenceRef,
    origin: ObservationOrigin,
    producer: &str,
    topic: Option<TopicBinding>,
    scope: UseScope,
) -> ObservationInput {
    ObservationInput {
        operation_id: JobId::new(),
        producer_item: producer.into(),
        evidence,
        origin,
        lane: "explicit-recording-or-window-lane".into(),
        topic,
        possible_thread_ids: vec![],
        use_scope: scope,
        processing_epochs: epochs(),
    }
}

#[test]
fn long_term_paging_advances_past_unavailable_episodes_and_never_lists_run_only() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let mut ids = vec![];
    for n in 0..4 {
        let source = setup.source(
            "public paging observation",
            SourceKind::Screen,
            StreamId::new(),
            1,
            n * 60,
            UseScope::LongTerm,
        );
        ids.push(
            setup
                .work
                .ingest(input(
                    source,
                    ObservationOrigin::VisibleState,
                    "unit",
                    None,
                    UseScope::LongTerm,
                ))
                .unwrap()
                .episode_id,
        );
    }
    ids.sort();
    let first = setup.work.episode(ids[0], &UseScope::LongTerm).unwrap();
    let hidden = first.record.episode.observations[0].source.clone();
    setup
        .sources
        .set_lifecycle(&hidden, SourceLifecycle::Excluded)
        .unwrap();
    let run = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let source = setup.source(
        "temporary observation",
        SourceKind::Screen,
        StreamId::new(),
        1,
        0,
        run.clone(),
    );
    let temporary = setup
        .work
        .ingest(input(
            source,
            ObservationOrigin::VisibleState,
            "unit",
            None,
            run,
        ))
        .unwrap()
        .episode_id;
    let first = setup.work.long_term_page(None, 1).unwrap();
    assert!(first.items.is_empty());
    assert_eq!(first.next, Some(ids[0]));
    let mut after = first.next;
    let mut got = vec![];
    loop {
        let page = setup.work.long_term_page(after, 1).unwrap();
        got.extend(page.items.into_iter().map(|e| e.record.episode.id));
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(got, ids[1..]);
    assert!(!got.contains(&temporary));
    assert!(setup.work.long_term_page(None, 0).is_err());
    assert!(setup.work.long_term_page(None, 101).is_err());
}
#[test]
fn two_days_three_apps_link_only_with_explicit_goal_and_temporal_neighbors_stay_separate() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let topic = s.topic(EntityId::new(), UseScope::LongTerm);
    let a = s
        .work
        .ingest(input(
            s.source(
                "请核对预算。",
                SourceKind::Microphone,
                StreamId::new(),
                1,
                0,
                UseScope::LongTerm,
            ),
            ObservationOrigin::Utterance,
            "audio-a",
            Some(topic.clone()),
            UseScope::LongTerm,
        ))
        .unwrap();
    let b = s
        .work
        .ingest(input(
            s.source(
                "预算表可见1200元。",
                SourceKind::Screen,
                StreamId::new(),
                1,
                40,
                UseScope::LongTerm,
            ),
            ObservationOrigin::VisibleState,
            "screen-b",
            Some(topic.clone()),
            UseScope::LongTerm,
        ))
        .unwrap();
    let c = s
        .work
        .ingest(input(
            s.source(
                "隔天另一文档引用。",
                SourceKind::ImportedDocument,
                StreamId::new(),
                1,
                86400,
                UseScope::LongTerm,
            ),
            ObservationOrigin::ImportedMaterial,
            "document-c",
            Some(topic),
            UseScope::LongTerm,
        ))
        .unwrap();
    assert_ne!(a.episode_id, b.episode_id);
    assert_ne!(b.episode_id, c.episode_id);
    assert_eq!(a.thread_ids, b.thread_ids);
    assert_eq!(a.thread_ids, c.thread_ids);
    let thread = s.work.thread(a.thread_ids[0], &UseScope::LongTerm).unwrap();
    assert_eq!(thread.thread.episodes.len(), 3);
    let unrelated = s
        .work
        .ingest(input(
            s.source(
                "另一场同时发生的对话。",
                SourceKind::Microphone,
                StreamId::new(),
                1,
                0,
                UseScope::LongTerm,
            ),
            ObservationOrigin::Utterance,
            "other-meeting",
            None,
            UseScope::LongTerm,
        ))
        .unwrap();
    assert_ne!(a.thread_ids, unrelated.thread_ids);
    let close = s
        .work
        .ingest(input(
            s.source(
                "没有对象绑定的邻近画面。",
                SourceKind::Screen,
                StreamId::new(),
                1,
                1,
                UseScope::LongTerm,
            ),
            ObservationOrigin::VisibleState,
            "nearby",
            None,
            UseScope::LongTerm,
        ))
        .unwrap();
    assert_ne!(a.thread_ids, close.thread_ids);
}

#[test]
fn continuous_utterances_split_on_pause_and_manual_split_keeps_stable_observation_ids() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let stream = StreamId::new();
    let mut commits = vec![];
    for (index, second) in [0, 4, 9, 120].into_iter().enumerate() {
        commits.push(
            s.work
                .ingest(input(
                    s.source(
                        &format!("逻辑原话{index}"),
                        SourceKind::Microphone,
                        stream,
                        index as u64 + 1,
                        second,
                        UseScope::LongTerm,
                    ),
                    ObservationOrigin::Utterance,
                    &format!("utterance-{index}"),
                    None,
                    UseScope::LongTerm,
                ))
                .unwrap(),
        );
    }
    assert_eq!(commits[0].episode_id, commits[1].episode_id);
    assert_eq!(commits[1].episode_id, commits[2].episode_id);
    assert_ne!(commits[2].episode_id, commits[3].episode_id);
    let selected = vec![commits[1].observation_key.clone()];
    let witness = s.source(
        &split_confirmation(commits[0].episode_id, &selected),
        SourceKind::UserCorrection,
        StreamId::new(),
        1,
        15,
        UseScope::LongTerm,
    );
    let command = SplitEpisodeCommand {
        operation_id: JobId::new(),
        episode_id: commits[0].episode_id,
        selected_keys: selected.clone(),
        confirmation: witness,
        use_scope: UseScope::LongTerm,
        processing_epochs: epochs(),
    };
    let split = s.work.split(command.clone()).unwrap();
    assert_eq!(split.moved_observations, selected);
    assert_eq!(
        s.work
            .episode(split.original_episode, &UseScope::LongTerm)
            .unwrap()
            .record
            .observation_keys
            .len(),
        2
    );
    assert_eq!(
        s.work
            .episode(split.new_episode, &UseScope::LongTerm)
            .unwrap()
            .record
            .observation_keys,
        selected
    );
    assert_eq!(
        s.work.split(command).unwrap().new_episode,
        split.new_episode
    );
    let count: i64 =
        s.db.read_view()
            .query(|c| c.query_row("SELECT count(*) FROM und_observations", [], |r| r.get(0)))
            .unwrap();
    assert_eq!(count, 4);
}

#[test]
fn repeated_sources_and_summaries_never_add_independent_support_and_revocation_hides_derivatives() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let stream = StreamId::new();
    let evidence = s.source(
        "原话仅支持核对预算。",
        SourceKind::Microphone,
        stream,
        1,
        0,
        UseScope::LongTerm,
    );
    let request = input(
        evidence.clone(),
        ObservationOrigin::Utterance,
        "stable-utterance",
        None,
        UseScope::LongTerm,
    );
    let first = s.work.ingest(request.clone()).unwrap();
    for _ in 0..20 {
        let mut next = request.clone();
        next.operation_id = JobId::new();
        next.processing_epochs.policy = 2;
        let replay = s.work.ingest(next).unwrap();
        assert!(!replay.changed);
        assert_eq!(replay.episode_id, first.episode_id);
    }
    let job = JobId::new();
    let summary = s
        .work
        .summarize(
            job,
            first.episode_id,
            &UseScope::LongTerm,
            "模型摘要不是新证据".into(),
            "test-model-output".into(),
            epochs(),
        )
        .unwrap();
    for _ in 0..10 {
        assert_eq!(
            s.work
                .summarize(
                    job,
                    first.episode_id,
                    &UseScope::LongTerm,
                    "模型摘要不是新证据".into(),
                    "test-model-output".into(),
                    epochs()
                )
                .unwrap()
                .revision,
            summary.revision
        );
    }
    let view = s
        .work
        .episode(first.episode_id, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(view.independent_support_groups, 1);
    assert!(view.summary.is_some());
    assert_eq!(view.record.episode.observations.len(), 1);
    let mut replay = request;
    replay.origin = ObservationOrigin::SelfReplay;
    assert!(s.work.ingest(replay.clone()).is_err());
    replay.origin = ObservationOrigin::ModelInference;
    assert!(s.work.ingest(replay).is_err());
    s.sources
        .set_lifecycle(&evidence.source, SourceLifecycle::Excluded)
        .unwrap();
    assert!(
        s.work
            .episode(first.episode_id, &UseScope::LongTerm)
            .is_err()
    );
}

#[test]
fn changed_transcript_updates_one_observation_and_run_only_graph_has_no_persistent_rows() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let topic = s.topic(EntityId::new(), scope.clone());
    let evidence = s.source(
        "周五核对预算。",
        SourceKind::Microphone,
        StreamId::new(),
        1,
        0,
        scope.clone(),
    );
    let req = input(
        evidence.clone(),
        ObservationOrigin::Utterance,
        "one",
        Some(topic),
        scope.clone(),
    );
    let first = s.work.ingest(req.clone()).unwrap();
    let mut source = s.sources.current(&evidence.source, &scope).unwrap();
    let mut view = s.sources.view(&evidence.source, &scope).unwrap();
    view.units[0].text = "下周五核对预算。".into();
    source = s
        .sources
        .publish_representation(&source.source, &source.revision, view, false)
        .unwrap();
    let mut update = req;
    update.operation_id = JobId::new();
    update.evidence.source_revision = source.revision;
    update.evidence.locator = EvidenceLocator::Text {
        unit: DocumentUnit::TranscriptSegment {
            segment_zero_based: 0,
        },
        start_char: 0,
        end_char: 8,
    };
    let changed = s.work.ingest(update).unwrap();
    assert_eq!(first.observation_key, changed.observation_key);
    assert_eq!(first.episode_id, changed.episode_id);
    assert_eq!(changed.observation_revision, 2);
    let rows: i64 =
        s.db.read_view()
            .query(|c| c.query_row("SELECT count(*) FROM und_observations", [], |r| r.get(0)))
            .unwrap();
    assert_eq!(rows, 0);
    assert!(
        s.work
            .episode(first.episode_id, &UseScope::LongTerm)
            .is_err()
    );
    s.work.end_run(run).unwrap();
    s.sources.end_run(run).unwrap();
    assert!(s.work.episode(first.episode_id, &scope).is_err());
}

#[test]
fn ambiguous_binding_and_cancel_are_not_persisted_as_confirmed_work() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let mut topic = s.topic(EntityId::new(), UseScope::LongTerm);
    topic.objective = "被模型改写而未获确认".into();
    let evidence = s.source(
        "仅有一段原话。",
        SourceKind::Microphone,
        StreamId::new(),
        1,
        0,
        UseScope::LongTerm,
    );
    assert!(
        s.work
            .ingest(input(
                evidence.clone(),
                ObservationOrigin::Utterance,
                "one",
                Some(topic),
                UseScope::LongTerm
            ))
            .is_err()
    );
    s.allowed.store(false, Ordering::Release);
    assert!(
        s.work
            .ingest(input(
                evidence,
                ObservationOrigin::Utterance,
                "one",
                None,
                UseScope::LongTerm
            ))
            .is_err()
    );
    let rows: i64 =
        s.db.read_view()
            .query(|c| c.query_row("SELECT count(*) FROM und_observations", [], |r| r.get(0)))
            .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn topic_switch_creates_new_episode_when_goal_returns_but_reuses_the_original_work_thread() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let stream = StreamId::new();
    let a = s.topic(EntityId::new(), UseScope::LongTerm);
    let b = s.topic(EntityId::new(), UseScope::LongTerm);
    let mut grouped = vec![];
    for (i, topic) in [a.clone(), b, a].into_iter().enumerate() {
        grouped.push(
            s.work
                .ingest(input(
                    s.source(
                        "有明确目标的原话。",
                        SourceKind::Microphone,
                        stream,
                        i as u64 + 1,
                        i as i64 * 4,
                        UseScope::LongTerm,
                    ),
                    ObservationOrigin::Utterance,
                    &format!("switch-{i}"),
                    Some(topic),
                    UseScope::LongTerm,
                ))
                .unwrap(),
        );
    }
    assert_ne!(grouped[0].episode_id, grouped[2].episode_id);
    assert_eq!(grouped[0].thread_ids, grouped[2].thread_ids);
    assert_ne!(grouped[0].thread_ids, grouped[1].thread_ids);
}

#[test]
fn two_utterances_in_one_recording_share_one_independent_support_group() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let old = s.source(
        "第一句预算。",
        SourceKind::Microphone,
        StreamId::new(),
        1,
        0,
        UseScope::LongTerm,
    );
    let current = s.sources.current(&old.source, &UseScope::LongTerm).unwrap();
    let mut view = s.sources.view(&old.source, &UseScope::LongTerm).unwrap();
    view.units.push(ParsedUnit {
        unit: DocumentUnit::TranscriptSegment {
            segment_zero_based: 1,
        },
        text: "第二句要求。".into(),
        audio_range: Some(EvidenceLocator::Audio {
            start_sample: 16000,
            end_sample: 32000,
            sample_rate: 16000,
            channel: 0,
        }),
    });
    let source = s
        .sources
        .publish_representation(&old.source, &current.revision, view, false)
        .unwrap();
    let mut refs = vec![];
    for n in 0..2 {
        refs.push(EvidenceRef {
            source: source.source.clone(),
            source_revision: source.revision.clone(),
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::TranscriptSegment {
                    segment_zero_based: n,
                },
                start_char: 0,
                end_char: 6,
            },
        });
    }
    let a = s
        .work
        .ingest(input(
            refs[0].clone(),
            ObservationOrigin::Utterance,
            "sentence-0",
            None,
            UseScope::LongTerm,
        ))
        .unwrap();
    let b = s
        .work
        .ingest(input(
            refs[1].clone(),
            ObservationOrigin::Utterance,
            "sentence-1",
            None,
            UseScope::LongTerm,
        ))
        .unwrap();
    assert_eq!(a.episode_id, b.episode_id);
    let episode = s.work.episode(a.episode_id, &UseScope::LongTerm).unwrap();
    assert_eq!(episode.record.episode.observations.len(), 2);
    assert_eq!(episode.independent_support_groups, 1);
}

#[test]
fn excluding_one_member_rebuilds_time_coverage_and_hides_an_old_summary() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let stream = StreamId::new();
    let first = s.source(
        "先前原话。",
        SourceKind::Microphone,
        stream,
        1,
        0,
        UseScope::LongTerm,
    );
    let second = s.source(
        "之后原话。",
        SourceKind::Microphone,
        stream,
        2,
        4,
        UseScope::LongTerm,
    );
    let a = s
        .work
        .ingest(input(
            first.clone(),
            ObservationOrigin::Utterance,
            "before",
            None,
            UseScope::LongTerm,
        ))
        .unwrap();
    let b = s
        .work
        .ingest(input(
            second,
            ObservationOrigin::Utterance,
            "after",
            None,
            UseScope::LongTerm,
        ))
        .unwrap();
    assert_eq!(a.episode_id, b.episode_id);
    s.work
        .summarize(
            JobId::new(),
            a.episode_id,
            &UseScope::LongTerm,
            "同时依赖两条原话的摘要".into(),
            "controlled-summary".into(),
            epochs(),
        )
        .unwrap();
    s.sources
        .set_lifecycle(&first.source, SourceLifecycle::Excluded)
        .unwrap();
    let available = s.work.episode(a.episode_id, &UseScope::LongTerm).unwrap();
    assert_eq!(available.unavailable_observations, 1);
    assert_eq!(available.independent_support_groups, 1);
    assert!(available.summary.is_none());
    let start = chrono::DateTime::parse_from_rfc3339("2026-10-12T02:00:04Z")
        .unwrap()
        .timestamp_millis();
    assert_eq!(available.record.start_ms, Some(start));
    assert_eq!(available.record.episode.observations.len(), 1);
}

#[test]
fn expired_topic_confirmation_hides_legacy_summary_and_thread_while_retaining_observation() {
    let directory = tempfile::tempdir().unwrap();
    let due = Arc::new(AtomicBool::new(false));
    let target = Arc::new(OnceLock::new());
    let setup = Setup::with_text_gate(directory.path(), {
        let due = due.clone();
        let target = target.clone();
        Arc::new(move |record| !due.load(Ordering::Acquire) || target.get() != Some(&record.source))
    });
    let scope = UseScope::LongTerm;
    let topic = setup.topic(EntityId::new(), scope.clone());
    let confirmation = topic.evidence[0].clone();
    target.set(confirmation.source.clone()).unwrap();
    let observation = setup.source(
        "可独立核对的资料原文",
        SourceKind::ImportedDocument,
        StreamId::new(),
        1,
        5,
        scope.clone(),
    );
    let committed = setup
        .work
        .ingest(input(
            observation.clone(),
            ObservationOrigin::ImportedMaterial,
            "independent-material",
            Some(topic),
            scope.clone(),
        ))
        .unwrap();
    let id = committed.episode_id;
    let thread = committed.thread_ids[0];
    let mut summary = setup
        .work
        .summarize(
            JobId::new(),
            id,
            &scope,
            "来自工作目标和原始观察的摘要".into(),
            "authored-regression-input".into(),
            epochs(),
        )
        .unwrap();
    assert_eq!(
        summary.dependencies,
        vec![observation.clone(), confirmation.clone()]
    );

    // Recreate the persisted shape of summaries written before topic references
    // were recorded explicitly. The current reader must close that gap as well.
    summary.dependencies.pop();
    let body = serde_json::to_string(&summary).unwrap();
    let spec = CommandSpec {
        idempotency_key: format!("und:test-legacy-summary:{id}"),
        input_hash: format!("{:x}", Sha256::digest(body.as_bytes())),
        epochs: epochs(),
        compare_and_swap: vec![],
    };
    setup
        .db
        .module_writer("UND")
        .unwrap()
        .command(
            &spec,
            || Ok(()),
            |tx| {
                tx.execute(
                    "UPDATE und_summaries SET record_json=?1 WHERE episode_id=?2",
                    [&body, &id.to_string()],
                )?;
                Ok(serde_json::json!(true))
            },
        )
        .unwrap();
    assert!(setup.work.episode(id, &scope).unwrap().summary.is_some());
    assert!(setup.work.thread(thread, &scope).is_ok());

    due.store(true, Ordering::Release);
    let sequence = setup.db.memory_seq().unwrap();
    let view = setup.work.episode(id, &scope).unwrap();
    assert_eq!(view.record.episode.observations, vec![observation.clone()]);
    assert_eq!(view.unavailable_observations, 0);
    assert!(view.summary.is_none() && view.record.episode.summary_dependency.is_none());
    assert!(view.record.topic_key.is_none() && view.record.episode.thread_ids.is_empty());
    assert!(setup.work.thread(thread, &scope).is_err());
    assert_eq!(setup.db.memory_seq().unwrap(), sequence);
    let deadline = chrono::Utc::now().timestamp_millis();
    setup
        .sources
        .expire_text_if_due(&confirmation.source, deadline, epochs(), |_, _| {
            due.load(Ordering::Acquire)
        })
        .unwrap();
    assert!(
        !setup
            .sources
            .display_raw_bytes(&confirmation.source, &scope)
            .unwrap()
            .is_empty()
    );
    drop(setup);

    let reopened = Setup::new(directory.path());
    let view = reopened.work.episode(id, &scope).unwrap();
    assert_eq!(view.record.episode.observations, vec![observation]);
    assert!(view.record.episode.thread_ids.is_empty() && view.summary.is_none());
    println!(
        "UND_TEXT_EXPIRY obsolete_thread_hidden=true legacy_summary_hidden=true source_observation_retained=true post_expiry_reopened=true"
    );
}

#[test]
fn permission_cut_at_final_commit_rolls_back_all_group_rows() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let copy = calls.clone();
    let store = EpisodeStore::new(
        s.db.module_writer("UND").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        Arc::new(move |_| copy.fetch_add(1, Ordering::AcqRel) < 2),
    );
    let reference = s.source(
        "撤权发生在最终提交。",
        SourceKind::Microphone,
        StreamId::new(),
        1,
        0,
        UseScope::LongTerm,
    );
    assert!(
        store
            .ingest(input(
                reference,
                ObservationOrigin::Utterance,
                "cancel-final",
                None,
                UseScope::LongTerm
            ))
            .is_err()
    );
    let counts:(i64,i64,i64)=s.db.read_view().query(|c|c.query_row("SELECT (SELECT count(*) FROM und_observations),(SELECT count(*) FROM und_episodes),(SELECT count(*) FROM und_threads)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))).unwrap();
    assert_eq!(counts, (0, 0, 0));
}

#[test]
#[ignore = "requires pinned real public raw files and recorded local OCR/ASR manifest"]
fn actual_public_references_keep_provenance_and_one_explicit_cross_day_thread_after_restart() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/understanding/public-replay-input.json")).unwrap(),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let mut topic = TopicBinding {
        goal_id: EntityId::new(),
        project: Some(EntityId::new()),
        objective: "仿真导入资料连通性核对".into(),
        object_ids: vec![],
        strength: LinkStrength::Explicit,
        evidence: vec![],
    };
    topic.evidence.push(s.source(
        &binding_confirmation(&topic),
        SourceKind::UserCorrection,
        StreamId::new(),
        1,
        0,
        UseScope::LongTerm,
    ));
    let mut results = vec![];
    let mut thread = None;
    let mut first_episode = None;
    for row in manifest["samples"].as_array().unwrap() {
        let start = std::time::Instant::now();
        let bytes = std::fs::read(root.join(row["path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            row["sha256"].as_str().unwrap()
        );
        let source: SourceRecord = serde_json::from_value(row["source_record"].clone()).unwrap();
        assert!(
            source
                .provenance
                .as_ref()
                .unwrap()
                .simulation_override
                .is_some()
        );
        let source = s.sources.accept(source, &bytes).unwrap();
        let view = RepresentationView {
            source: source.source.clone(),
            revision: source.revision.clone(),
            units: serde_json::from_value(row["units"].clone()).unwrap(),
            gaps: vec![],
            audio_layout: serde_json::from_value(row["audio_layout"].clone()).unwrap(),
            image_layout: serde_json::from_value(row["image_layout"].clone()).unwrap(),
            extensions: vec![],
        };
        let unit = view
            .units
            .iter()
            .max_by_key(|u| u.text.len())
            .unwrap()
            .clone();
        let source = s
            .sources
            .publish_representation(&source.source, &source.revision, view, false)
            .unwrap();
        let reference = EvidenceRef {
            source: source.source.clone(),
            source_revision: source.revision.clone(),
            locator: EvidenceLocator::Text {
                unit: unit.unit,
                start_char: 0,
                end_char: unit.text.chars().count().min(120) as u32,
            },
        };
        let request = input(
            reference,
            if source.kind == SourceKind::ImportedAudio {
                ObservationOrigin::Utterance
            } else {
                ObservationOrigin::ImportedMaterial
            },
            row["id"].as_str().unwrap(),
            Some(topic.clone()),
            UseScope::LongTerm,
        );
        let grouped = s.work.ingest(request.clone()).unwrap();
        if let Some(id) = thread {
            assert_eq!(grouped.thread_ids, vec![id]);
        } else {
            thread = Some(grouped.thread_ids[0]);
            first_episode = Some(grouped.episode_id);
        }
        for _ in 0..5 {
            let mut retry = request.clone();
            retry.operation_id = JobId::new();
            assert!(!s.work.ingest(retry).unwrap().changed);
        }
        assert_eq!(
            s.work
                .episode(grouped.episode_id, &UseScope::LongTerm)
                .unwrap()
                .independent_support_groups,
            1
        );
        results.push(serde_json::json!({"id":row["id"],"source_sha256":source.content_sha256,"origin":request.origin,"episode_id":grouped.episode_id,"seconds_including_receive_and_five_retries":start.elapsed().as_secs_f64(),"retry_kept_identity":true,"original_time_unknown":matches!(source.provenance.unwrap().original_time,OccurrenceTime::Unknown{..})}));
    }
    let count = results.len();
    assert_eq!(count, 9);
    let thread = thread.unwrap();
    assert_eq!(
        s.work
            .thread(thread, &UseScope::LongTerm)
            .unwrap()
            .thread
            .episodes
            .len(),
        count
    );
    let summary_job = JobId::new();
    let summary = s
        .work
        .summarize(
            summary_job,
            first_episode.unwrap(),
            &UseScope::LongTerm,
            "此摘要只是归组界面说明，不是独立工作事实。".into(),
            "controlled-derived-summary".into(),
            epochs(),
        )
        .unwrap();
    assert_eq!(summary.dependencies.len(), 2);
    assert!(summary.dependencies.contains(&topic.evidence[0]));
    drop(s);
    let s = Setup::new(temp.path());
    assert_eq!(
        s.work
            .thread(thread, &UseScope::LongTerm)
            .unwrap()
            .thread
            .episodes
            .len(),
        count
    );
    assert_eq!(
        s.work
            .episode(first_episode.unwrap(), &UseScope::LongTerm)
            .unwrap()
            .independent_support_groups,
        1
    );
    let mut read_ms = vec![];
    let mut thread_ms = vec![];
    for i in 0..300 {
        let id: EntityId =
            serde_json::from_value(results[i % count]["episode_id"].clone()).unwrap();
        let started = std::time::Instant::now();
        s.work.episode(id, &UseScope::LongTerm).unwrap();
        read_ms.push(started.elapsed().as_secs_f64() * 1000.);
        if i % 10 == 0 {
            let started = std::time::Instant::now();
            s.work.thread(thread, &UseScope::LongTerm).unwrap();
            thread_ms.push(started.elapsed().as_secs_f64() * 1000.);
        }
    }
    read_ms.sort_by(f64::total_cmp);
    thread_ms.sort_by(f64::total_cmp);
    let performance = serde_json::json!({"episode_queries":300,"episode_read_median_ms":read_ms[150],"episode_read_p95_ms":read_ms[284],"thread_queries":30,"nine_episode_thread_median_ms":thread_ms[15],"nine_episode_thread_p95_ms":thread_ms[28],"limits":"Local debug, 9 real-source small graph, no inference and warm file cache. Not the 180-day/100k-vector or full continuous-pipeline target."});
    let report = serde_json::json!({"sources":count,"recorded_ocr_images":4,"recorded_asr_real_wavs":4,"raw_public_documents":1,"explicit_threads":1,"after_restart_same_thread":true,"summary_adds_independent_support":false,"performance":performance,"cases":results,"limits":manifest["limits"],"quality_limit":"Explicit user-scope test grouping, not semantic automatic-association accuracy. No authorship, completion or real project contribution inferred. Recorded model outputs are replayed, not generated by this run."});
    std::fs::write(
        root.join("artifacts/understanding/public-replay-results.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "requires actual three application captures, local OCR and pinned public-source manifest"]
fn actual_three_application_snapshots_across_two_simulated_days_preserve_one_explicit_goal() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use memoweave_model_gateway::*;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/screen/actions/manifest.json")).unwrap(),
    )
    .unwrap();
    let replay: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/understanding/public-replay-input.json")).unwrap(),
    )
    .unwrap();
    let template: SourceRecord =
        serde_json::from_value(replay["samples"][0]["source_record"].clone()).unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let model = LocalProvider::open(config_for_install(&root, python, "ocr")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let mut topic = TopicBinding {
        goal_id: EntityId::new(),
        project: Some(EntityId::new()),
        objective: "跨应用导入快照核对，仿真目标".into(),
        object_ids: vec![],
        strength: LinkStrength::Explicit,
        evidence: vec![],
    };
    topic.evidence.push(s.source(
        &binding_confirmation(&topic),
        SourceKind::UserCorrection,
        StreamId::new(),
        1,
        0,
        UseScope::LongTerm,
    ));
    let mut thread = None;
    let mut results = vec![];
    for (i, id) in ["vscode-00", "writer-00", "form-01"]
        .into_iter()
        .enumerate()
    {
        let row = manifest["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap();
        let snapshot = &row["after"];
        let raw = std::fs::read(root.join(snapshot["path"].as_str().unwrap())).unwrap();
        let mut record = template.clone();
        record.source.stream_id = StreamId::new();
        record.revision.entity_id = EntityId::new();
        record.revision.revision_id = RevisionId::new();
        record.content_sha256 = format!("{:x}", Sha256::digest(&raw));
        record.content_bytes = raw.len() as u64;
        assert_eq!(record.content_sha256, snapshot["sha256"].as_str().unwrap());
        record.display_name = format!("公开/虚构三应用快照 {id}");
        record.resource.id = format!("explicit-imported-snapshot-{id}");
        let mut at = record.time.captured_at.clone();
        at.utc += chrono::Duration::days((i % 2) as i64);
        record.time.captured_at = at.clone();
        record.time.occurred = OccurrenceTime::Known { at };
        record.provenance.as_mut().unwrap().simulation_override =
            Some(record.time.occurred.clone());
        let source = s.sources.accept(record, &raw).unwrap();
        let job = JobId::new();
        let req = InferenceRequest {
            schema_version: 1,
            request_id: job,
            capability: Capability::Ocr,
            model_identity: model.model_identity().into(),
            input_revision: source.revision.clone(),
            source: source.source.clone(),
            epochs: epochs(),
            use_scope: UseScope::LongTerm,
            input: InferenceInput::Image {
                encoded_base64: STANDARD.encode(raw),
                mime_type: "image/png".into(),
            },
        };
        let result = model
            .infer_checked(&req, &AtomicBool::new(false), || true)
            .unwrap();
        let InferenceOutput::Ocr {
            lines,
            image_width,
            image_height,
        } = result.output
        else {
            panic!("OCR required")
        };
        assert!(!lines.is_empty());
        assert_eq!(u64::from(image_width), snapshot["width"].as_u64().unwrap());
        assert_eq!(
            u64::from(image_height),
            snapshot["height"].as_u64().unwrap()
        );
        let units: Vec<_> = lines
            .into_iter()
            .enumerate()
            .map(|(n, line)| ParsedUnit {
                unit: DocumentUnit::OcrLine {
                    line_zero_based: n as u32,
                },
                text: line.text,
                audio_range: None,
            })
            .collect();
        let quoted = units.iter().max_by_key(|u| u.text.len()).unwrap().clone();
        let view = RepresentationView {
            source: source.source.clone(),
            revision: source.revision.clone(),
            units,
            gaps: vec![],
            audio_layout: None,
            image_layout: Some(ImageLayout {
                width: image_width,
                height: image_height,
            }),
            extensions: vec![RepresentationExtension {
                namespace: "UND.replay".into(),
                schema_version: 1,
                artifact: TextArtifact::Excerpt,
                payload: serde_json::json!({"model_identity":model.model_identity(),"application":row["application"],"imported_reference_not_native_capability":true}),
                dependencies: vec![],
            }],
        };
        let source = s
            .sources
            .publish_representation(&source.source, &source.revision, view, false)
            .unwrap();
        let evidence = EvidenceRef {
            source: source.source.clone(),
            source_revision: source.revision,
            locator: EvidenceLocator::Text {
                unit: quoted.unit,
                start_char: 0,
                end_char: quoted.text.chars().count().min(120) as u32,
            },
        };
        let grouped = s
            .work
            .ingest(input(
                evidence,
                ObservationOrigin::ImportedMaterial,
                id,
                Some(topic.clone()),
                UseScope::LongTerm,
            ))
            .unwrap();
        if let Some(t) = thread {
            assert_eq!(grouped.thread_ids, vec![t]);
        } else {
            thread = Some(grouped.thread_ids[0]);
        }
        results.push(serde_json::json!({"id":id,"application":row["application"],"raw_sha256":source.content_sha256,"episode_id":grouped.episode_id,"local_ocr_processing_ms":result.processing_ms,"model_identity":model.model_identity()}));
    }
    model.unload();
    let thread = thread.unwrap();
    assert_eq!(
        s.work
            .thread(thread, &UseScope::LongTerm)
            .unwrap()
            .thread
            .episodes
            .len(),
        3
    );
    std::fs::write(root.join("artifacts/understanding/three-applications.json"),serde_json::to_vec_pretty(&serde_json::json!({"applications":3,"simulated_days":2,"threads":1,"cases":results,"limits":"Actual VS Code/Writer/local Chrome form images rerun through local AppContainer OCR, imported as reference material. Explicit fictional grouping goal; no automatic semantic association, authorship, success or live native capability claim."})).unwrap()).unwrap();
}
