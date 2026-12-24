//! Synthetic contract fixtures; real dual-device audio is a separate evaluation.
use memoweave_domain::*;
use memoweave_ingestion::{canonical_links::*, duplicates::*, *};
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::*;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    allowed: Arc<AtomicBool>,
}
impl Setup {
    fn new(path: &Path) -> Self {
        let mut migrations = MigrationRegistry::default();
        for migration in [
            migration(),
            binary_retention_migration(),
            canonical_links_migration(),
        ] {
            migrations.register(migration).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([43; 16]), [23; 32]);
        let db = Storage::open(
            path.join("main.db"),
            key.database_key().unwrap(),
            &migrations,
        )
        .unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let gate = allowed.clone();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
            Arc::new(move |_, _| gate.load(Ordering::SeqCst)),
        ));
        Self {
            db,
            sources,
            allowed,
        }
    }
    fn links(&self) -> CanonicalLinks {
        let gate = self.allowed.clone();
        let dg = gate.clone();
        CanonicalLinks::new(
            self.db.module_writer("ING").unwrap(),
            self.db.read_view(),
            self.sources.clone(),
            DuplicateDetector::new(
                self.sources.clone(),
                Arc::new(move |_| dg.load(Ordering::SeqCst)),
            ),
            Arc::new(move |_| gate.load(Ordering::SeqCst)),
        )
    }
    fn source(
        &self,
        text: &str,
        ms: i64,
        device: DeviceId,
        scope: UseScope,
        kind: SourceKind,
    ) -> EvidenceRef {
        let at = TimeMark {
            utc: chrono::DateTime::from_timestamp_millis(ms).unwrap(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let audio = matches!(kind, SourceKind::Microphone | SourceKind::ImportedAudio);
        let imported_document = kind == SourceKind::ImportedDocument;
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let record = SourceRecord {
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
            kind,
            resource: Resource {
                channel: if audio {
                    Channel::Microphone
                } else if imported_document {
                    Channel::File
                } else {
                    Channel::TextInput
                },
                id: "synthetic-contract-input".into(),
            },
            display_name: "合成契约夹具，无真实音频声明".into(),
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
            purpose: if matches!(scope, UseScope::RunOnly { .. }) {
                ImportPurpose::ThisRun
            } else {
                ImportPurpose::Background
            },
            use_scope: scope,
            availability: SourceAvailability {
                raw: pending.clone(),
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        };
        let saved = self.sources.accept(record, text.as_bytes()).unwrap();
        let unit = if audio {
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            }
        } else if saved.kind == SourceKind::UserCorrection {
            DocumentUnit::UserStatement
        } else {
            DocumentUnit::Text
        };
        let range = EvidenceLocator::Audio {
            start_sample: 0,
            end_sample: 160000,
            sample_rate: 16000,
            channel: 0,
        };
        let view = RepresentationView {
            source: saved.source.clone(),
            revision: saved.revision.clone(),
            units: vec![ParsedUnit {
                unit: unit.clone(),
                text: text.into(),
                audio_range: audio.then_some(range),
            }],
            gaps: vec![],
            audio_layout: audio.then_some(AudioLayout {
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
    fn probe(&self, left: EvidenceRef, right: EvidenceRef) -> DuplicateProbe {
        DuplicateProbe {
            operation: JobId::new(),
            left,
            right,
            left_origin: CaptureOrigin::Original,
            right_origin: CaptureOrigin::Original,
            use_scope: UseScope::LongTerm,
        }
    }
    fn group(&self, e: &EvidenceRef) -> String {
        self.sources
            .resolve(e, &UseScope::LongTerm)
            .unwrap()
            .canonical_group
    }
}
const LONG: &str = "请各位核对本周的预算差异，重点检查合同金额、付款时间和验收附件。发现问题先记录原始凭证编号，明天下午把核对清单交给项目负责人，并且保留尚未得到确认的事项。";

#[test]
#[ignore = "requires frozen public WAVs, recorded actual SenseVoice outputs, and duplicate_replay.py manifest; not fresh ASR or real dual-device capture"]
fn actual_public_audio_transcripts_keep_original_provenance_in_one_hundred_association_pairs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let manifest_path = root.join("artifacts/ingestion/duplicate-replay.json");
    let bytes = std::fs::read(&manifest_path).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let detector = DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true));
    let links = s.links();
    let mut rows = vec![];
    let mut positives = 0;
    let mut correct = 0;
    let mut false_merge = 0;
    for pair in manifest["pairs"].as_array().unwrap() {
        let mut evidence = vec![];
        for side in ["left", "right"] {
            let input = &pair[side];
            let path = root
                .join(input["audio_path"].as_str().unwrap())
                .canonicalize()
                .unwrap();
            assert!(path.starts_with(root.join("data/public/derived").canonicalize().unwrap()));
            let raw = std::fs::read(path).unwrap();
            let record: SourceRecord =
                serde_json::from_value(input["source_record"].clone()).unwrap();
            assert_eq!(format!("{:x}", Sha256::digest(&raw)), record.content_sha256);
            assert!(matches!(
                record.provenance.as_ref().unwrap().original_time,
                OccurrenceTime::Unknown { .. }
            ));
            assert!(
                record
                    .provenance
                    .as_ref()
                    .unwrap()
                    .simulation_override
                    .is_some()
            );
            let saved = s.sources.accept(record, &raw).unwrap();
            let unit = DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            };
            let samples = input["audio_samples"].as_u64().unwrap();
            let rate = input["sample_rate"].as_u64().unwrap() as u32;
            let text = input["transcript"].as_str().unwrap();
            let view = RepresentationView {
                source: saved.source.clone(),
                revision: saved.revision.clone(),
                units: vec![ParsedUnit {
                    unit: unit.clone(),
                    text: text.into(),
                    audio_range: Some(EvidenceLocator::Audio {
                        start_sample: 0,
                        end_sample: samples,
                        sample_rate: rate,
                        channel: 0,
                    }),
                }],
                audio_layout: Some(AudioLayout {
                    samples_per_channel: samples,
                    sample_rate: rate,
                    channels: 1,
                }),
                image_layout: None,
                gaps: vec![],
                extensions: vec![],
            };
            let parsed = s
                .sources
                .publish_representation(&saved.source, &saved.revision, view, false)
                .unwrap();
            evidence.push(EvidenceRef {
                source: parsed.source,
                source_revision: parsed.revision,
                locator: EvidenceLocator::Text {
                    unit,
                    start_char: 0,
                    end_char: text.chars().count() as u32,
                },
            });
        }
        let probe = DuplicateProbe {
            operation: JobId::new(),
            left: evidence[0].clone(),
            right: evidence[1].clone(),
            left_origin: serde_json::from_value(pair["left"]["origin"].clone()).unwrap(),
            right_origin: serde_json::from_value(pair["right"]["origin"].clone()).unwrap(),
            use_scope: UseScope::LongTerm,
        };
        let start = std::time::Instant::now();
        let assessment = detector.assess(&probe).unwrap();
        let classify_ms = start.elapsed().as_secs_f64() * 1000.0;
        let same = assessment.decision == DuplicateDecision::SameEvent;
        let mut commit_ms = None;
        let mut review_ms = None;
        if same {
            let start = std::time::Instant::now();
            let result = links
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
            commit_ms = Some(start.elapsed().as_secs_f64() * 1000.0);
            assert!(!result.creates_business_event);
            assert_eq!(s.group(&evidence[0]), s.group(&evidence[1]));
            let start = std::time::Instant::now();
            assert!(
                links
                    .group_status(&evidence[0].source, &UseScope::LongTerm)
                    .unwrap()
                    .current_verified
            );
            review_ms = Some(start.elapsed().as_secs_f64() * 1000.0);
        } else {
            assert_ne!(s.group(&evidence[0]), s.group(&evidence[1]));
        }
        let expected = pair["expected_same_event"].as_bool().unwrap();
        if expected {
            positives += 1;
            correct += usize::from(same);
        } else {
            false_merge += usize::from(same);
        }
        rows.push(serde_json::json!({"id":pair["id"],"expected_same_event":expected,"assessment":assessment,"classify_ms":classify_ms,"commit_ms":commit_ms,"review_ms":review_ms}));
    }
    let report = serde_json::json!({"pairs":rows,"positive_pairs":positives,"true_merges":correct,"negative_pairs":rows.len()-positives,"false_merges":false_merge,"manifest_sha256":format!("{:x}",Sha256::digest(bytes)),"limits":manifest["limits"],"timing_limits":"Debug Rust, hot readonly SQLCipher pool; imports and recorded ASR replay excluded from classifier latency. Counterfactual device/time/origin metadata, 40 distinct real clips, no actual dual-device capture."});
    std::fs::write(
        root.join("artifacts/ingestion/duplicate-replay-results.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert_eq!((positives, correct, false_merge), (20, 20, 0));
}

#[test]
fn one_hundred_synthetic_pairs_separate_alignment_time_replay_and_short_repeated_commands() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let detector = DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true));
    let devices = [DeviceId::new(), DeviceId::new()];
    let mut positive = 0;
    let mut matched = 0;
    let mut false_merge = 0;
    for i in 0..100 {
        let at = 1_790_000_000_000 + i * 60000;
        let category = i % 5;
        let text = if category == 3 {
            "周五交预算".to_string()
        } else {
            format!("第{i}次例会，{LONG}")
        };
        let left = s.source(
            &text,
            at,
            devices[0],
            UseScope::LongTerm,
            SourceKind::Microphone,
        );
        let other = if category == 2 {
            "本次只讨论新职员入职培训和办公场所预约，接着安排周末社团活动，以上均与预算核对没有关系。请保留这些不同对话的独立记录和时间，不要据相邻窗口去合并。".into()
        } else {
            text.clone()
        };
        let right = s.source(
            &other,
            at + if category == 1 { 3600000 } else { 100 },
            devices[1],
            UseScope::LongTerm,
            SourceKind::Microphone,
        );
        let mut probe = s.probe(left, right);
        if category == 4 {
            probe.right_origin = CaptureOrigin::OwnReplay;
        }
        let result = detector.assess(&probe).unwrap();
        if category == 0 {
            positive += 1;
            matched += usize::from(result.decision == DuplicateDecision::SameEvent);
        } else {
            false_merge += usize::from(result.decision == DuplicateDecision::SameEvent);
        }
    }
    assert_eq!((positive, matched, false_merge), (20, 20, 0));
}

#[test]
fn merge_detach_restart_and_one_hundred_retries_preserve_sources_and_only_invalidate_dependents() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let a = s.source(
        LONG,
        1_790_000_000_000,
        DeviceId::new(),
        UseScope::LongTerm,
        SourceKind::Microphone,
    );
    let b = s.source(
        LONG,
        1_790_000_000_100,
        DeviceId::new(),
        UseScope::LongTerm,
        SourceKind::Microphone,
    );
    let feedback = s.source(
        "已收到清单，第三项还要补充金额。",
        1_790_003_600_000,
        DeviceId::new(),
        UseScope::LongTerm,
        SourceKind::Microphone,
    );
    let before = s.group(&a);
    let op = CanonicalOperation {
        operation: RunId::new(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        use_scope: UseScope::LongTerm,
        action: CanonicalAction::AutoLink {
            probe: s.probe(a.clone(), b.clone()),
        },
    };
    let links = s.links();
    let receipt = links.apply(op.clone()).unwrap();
    assert!(!receipt.creates_business_event);
    assert_eq!(s.group(&a), s.group(&b));
    assert_ne!(s.group(&a), s.group(&feedback));
    assert_eq!(
        [s.group(&a), s.group(&b), s.group(&feedback)]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2
    );
    for _ in 0..100 {
        assert_eq!(links.apply(op.clone()).unwrap().generation, 1);
    }
    let members = vec![b.source.clone()];
    let confirmation = s.source(
        &canonical_detach_confirmation(&a.source, &members),
        1_790_003_700_000,
        DeviceId::new(),
        UseScope::LongTerm,
        SourceKind::UserCorrection,
    );
    let split = CanonicalOperation {
        operation: RunId::new(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        use_scope: UseScope::LongTerm,
        action: CanonicalAction::Detach {
            anchor: a.clone(),
            members,
            confirmation,
        },
    };
    assert_eq!(links.apply(split.clone()).unwrap().generation, 2);
    assert_ne!(s.group(&a), s.group(&b));
    assert_eq!(s.group(&a), before);
    let ids = (a.source.clone(), b.source.clone());
    drop(links);
    drop(s);
    let s = Setup::new(temp.path());
    let links = s.links();
    assert_eq!(links.history(&ids.0, &UseScope::LongTerm).unwrap().len(), 2);
    assert_eq!(links.apply(split).unwrap().generation, 2);
    assert_ne!(s.group(&a), s.group(&b));
    let forbidden:i64=s.db.read_view().query(|c|c.query_row("SELECT COUNT(*) FROM sto_outbox WHERE topic LIKE 'task.%' OR topic LIKE 'execution.%' OR topic LIKE 'reminder.%'",[],|r|r.get(0))).unwrap();
    assert_eq!(forbidden, 0);
}

#[test]
fn run_only_links_and_history_never_reach_sql_and_end_with_the_run() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let count = || {
        s.db.read_view()
            .query(|c| {
                c.query_row(
                    "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .unwrap()
    };
    let before = count();
    let a = s.source(
        LONG,
        1_790_000_000_000,
        DeviceId::new(),
        scope.clone(),
        SourceKind::Microphone,
    );
    let b = s.source(
        LONG,
        1_790_000_000_100,
        DeviceId::new(),
        scope.clone(),
        SourceKind::Microphone,
    );
    let mut probe = s.probe(a.clone(), b.clone());
    probe.use_scope = scope.clone();
    let op = CanonicalOperation {
        operation: RunId::new(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        use_scope: scope.clone(),
        action: CanonicalAction::AutoLink { probe },
    };
    let links = s.links();
    let merged = links.apply(op.clone()).unwrap();
    assert_eq!(merged.generation, 1);
    assert_eq!(
        s.sources.resolve(&a, &scope).unwrap().canonical_group,
        s.sources.resolve(&b, &scope).unwrap().canonical_group
    );
    for _ in 0..100 {
        assert_eq!(links.apply(op.clone()).unwrap().generation, 1);
    }
    assert_eq!(links.history(&a.source, &scope).unwrap().len(), 1);
    assert_eq!(count(), before);
    assert!(s.sources.resolve(&a, &UseScope::LongTerm).is_err());
    let members = vec![b.source.clone()];
    let confirmation = s.source(
        &canonical_detach_confirmation(&a.source, &members),
        1_790_001_000_000,
        DeviceId::new(),
        scope.clone(),
        SourceKind::UserCorrection,
    );
    let split = CanonicalOperation {
        operation: RunId::new(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        use_scope: scope.clone(),
        action: CanonicalAction::Detach {
            anchor: a.clone(),
            members,
            confirmation,
        },
    };
    assert_eq!(links.apply(split).unwrap().generation, 2);
    assert_eq!(links.history(&a.source, &scope).unwrap().len(), 2);
    assert_eq!(
        links.apply(op).unwrap().generation,
        1,
        "historical receipt survives a later split without replaying the merge"
    );
    assert_ne!(
        s.sources.resolve(&a, &scope).unwrap().canonical_group,
        s.sources.resolve(&b, &scope).unwrap().canonical_group
    );
    assert_eq!(count(), before);
    links.end_run(run).unwrap();
    assert!(links.history(&a.source, &scope).unwrap().is_empty());
    assert_ne!(
        s.sources.resolve(&a, &scope).unwrap().canonical_group,
        s.sources.resolve(&b, &scope).unwrap().canonical_group
    );
    s.sources.end_run(run).unwrap();
    assert!(s.sources.resolve(&a, &scope).is_err());
    assert_eq!(count(), before);
}

#[test]
fn changed_transcript_proofs_require_review_without_inventing_independent_support() {
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let temp = tempfile::tempdir().unwrap();
        let s = Setup::new(temp.path());
        let a = s.source(
            LONG,
            1_790_000_000_000,
            DeviceId::new(),
            scope.clone(),
            SourceKind::Microphone,
        );
        let b = s.source(
            LONG,
            1_790_000_000_100,
            DeviceId::new(),
            scope.clone(),
            SourceKind::Microphone,
        );
        let mut probe = s.probe(a.clone(), b.clone());
        probe.use_scope = scope.clone();
        let links = s.links();
        links
            .apply(CanonicalOperation {
                operation: RunId::new(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: scope.clone(),
                action: CanonicalAction::AutoLink { probe },
            })
            .unwrap();
        let initial = links.group_status(&a.source, &scope).unwrap();
        assert!(initial.current_verified);
        assert_eq!(initial.checked_edges, 1);
        let refs = s.sources.byte_references(&a.source, &scope).unwrap();
        assert_eq!(refs.references.len(), 1);
        assert_eq!(refs.references[0].source, b.source);
        let mut view = s.sources.view(&b.source, &scope).unwrap();
        view.units[0].text = "更正转录：这次谈的是另一份需要核实的资料。".into();
        s.sources
            .publish_representation(&b.source, &b.source_revision, view, false)
            .unwrap();
        let status = links.group_status(&a.source, &scope).unwrap();
        assert!(status.needs_review);
        assert!(!status.current_verified);
        assert_eq!(status.group, initial.group);
        assert_eq!(
            s.sources.resolve(&a, &scope).unwrap().canonical_group,
            links.group_status(&b.source, &scope).unwrap().group
        );
    }
}

#[test]
fn the_final_commit_gate_prevents_both_durable_and_volatile_association() {
    use std::sync::atomic::AtomicUsize;
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let temp = tempfile::tempdir().unwrap();
        let s = Setup::new(temp.path());
        let a = s.source(
            LONG,
            1_790_000_000_000,
            DeviceId::new(),
            scope.clone(),
            SourceKind::Microphone,
        );
        let b = s.source(
            LONG,
            1_790_000_000_100,
            DeviceId::new(),
            scope.clone(),
            SourceKind::Microphone,
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let links = CanonicalLinks::new(
            s.db.module_writer("ING").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true)),
            Arc::new(move |_| count.fetch_add(1, Ordering::SeqCst) == 0),
        );
        let mut probe = s.probe(a.clone(), b.clone());
        probe.use_scope = scope.clone();
        assert!(
            links
                .apply(CanonicalOperation {
                    operation: RunId::new(),
                    processing_epochs: Epochs {
                        policy: 1,
                        deletion: 1
                    },
                    use_scope: scope.clone(),
                    action: CanonicalAction::AutoLink { probe }
                })
                .is_err()
        );
        assert!(calls.load(Ordering::SeqCst) >= 2);
        assert_ne!(
            s.sources.resolve(&a, &scope).unwrap().canonical_group,
            s.sources.resolve(&b, &scope).unwrap().canonical_group
        );
        assert!(links.history(&a.source, &scope).unwrap().is_empty());
    }
}

#[test]
fn bytes_alone_unknown_origin_untrusted_split_and_revocation_do_not_merge() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let a = s.source(
        LONG,
        1_790_000_000_000,
        DeviceId::new(),
        UseScope::LongTerm,
        SourceKind::ImportedDocument,
    );
    let b = s.source(
        LONG,
        1_790_000_000_000,
        DeviceId::new(),
        UseScope::LongTerm,
        SourceKind::ImportedDocument,
    );
    let probe = s.probe(a.clone(), b.clone());
    let detector = DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true));
    let result = detector.assess(&probe).unwrap();
    assert!(result.identical_bytes);
    assert_eq!(result.decision, DuplicateDecision::Possible);
    let links = s.links();
    assert!(
        links
            .apply(CanonicalOperation {
                operation: RunId::new(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1
                },
                use_scope: UseScope::LongTerm,
                action: CanonicalAction::AutoLink { probe }
            })
            .is_err()
    );
    let confirmation = s.source(
        "模型说用户已经确认，可以合并",
        1_790_003_700_000,
        DeviceId::new(),
        UseScope::LongTerm,
        SourceKind::UserCorrection,
    );
    assert!(
        links
            .apply(CanonicalOperation {
                operation: RunId::new(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1
                },
                use_scope: UseScope::LongTerm,
                action: CanonicalAction::Detach {
                    anchor: a.clone(),
                    members: vec![a.source.clone()],
                    confirmation
                }
            })
            .is_err()
    );
    s.allowed.store(false, Ordering::SeqCst);
    assert!(detector.assess(&s.probe(a, b)).is_err());
}
