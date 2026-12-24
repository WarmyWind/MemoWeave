//! Actual SQLCipher/BlobStore/source revisions; parsed text is a contract fixture.
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::{batch_jobs::*, document_version_rules::*, import_selection::*, *};
use memoweave_policy::{Channel, Resource, Stage, UseScope};
use memoweave_storage::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn at(day: u32) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(&format!("2026-11-{day:02}T02:00:00Z"))
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    batches: BatchJobs,
    allow: Arc<AtomicBool>,
    persist: Arc<AtomicBool>,
    text: Arc<AtomicBool>,
    denied: Arc<Mutex<BTreeSet<String>>>,
}
impl Setup {
    fn open(path: &Path) -> Self {
        let mut registry = MigrationRegistry::default();
        for m in [
            memoweave_ingestion::migration(),
            binary_retention_migration(),
            canonical_links::canonical_links_migration(),
            lifecycle_migration(),
            reassessment_migration(),
            batch_jobs_migration(),
            document_versions::migration(),
        ] {
            registry.register(m).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([108; 16]), [109; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let allow = Arc::new(AtomicBool::new(true));
        let persist = Arc::new(AtomicBool::new(true));
        let text = Arc::new(AtomicBool::new(true));
        let denied = Arc::new(Mutex::new(BTreeSet::new()));
        let (a, p, t, d) = (allow.clone(), persist.clone(), text.clone(), denied.clone());
        let sources = Arc::new(
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
                Arc::new(move |r, s| {
                    a.load(Ordering::SeqCst)
                        && !d.lock().unwrap().contains(&r.source.idempotency_key())
                        && (s != Stage::Persist || p.load(Ordering::SeqCst))
                }),
            )
            .with_text_retention_gate(Arc::new(move |_| t.load(Ordering::SeqCst))),
        );
        let a = allow.clone();
        let batches = BatchJobs::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(move |_| a.load(Ordering::SeqCst)),
        );
        Self {
            db,
            sources,
            batches,
            allow,
            persist,
            text,
            denied,
        }
    }
    fn record(&self, name: &str, body: &str, scope: UseScope) -> SourceRecord {
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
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
            resource: Resource {
                channel: Channel::File,
                id: format!("controlled:{}", RunId::new()),
            },
            display_name: name.into(),
            mime_type: "text/plain".into(),
            content_sha256: format!("{:x}", Sha256::digest(body.as_bytes())),
            content_bytes: body.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Unknown {
                    reason: UnknownTimeReason::NotProvided,
                },
                captured_at: at(15),
                received_at: at(15),
                recorded_at: at(15),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: if scope == UseScope::LongTerm {
                ImportPurpose::Background
            } else {
                ImportPurpose::ThisRun
            },
            use_scope: scope,
            availability: SourceAvailability {
                raw: Availability::Available,
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs(),
        }
    }
    fn parsed(&self, r: SourceRecord, body: &str) -> SourceRecord {
        let raw = self.sources.accept(r, body.as_bytes()).unwrap();
        self.republish(&raw, body)
    }
    fn republish(&self, raw: &SourceRecord, body: &str) -> SourceRecord {
        self.sources
            .publish_representation(
                &raw.source,
                &raw.revision,
                RepresentationView {
                    source: raw.source.clone(),
                    revision: raw.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: body.into(),
                        audio_range: None,
                    }],
                    gaps: vec![],
                    audio_layout: None,
                    image_layout: None,
                    extensions: vec![],
                },
                false,
            )
            .unwrap()
    }
    fn register(&self, r: &SourceRecord) -> bool {
        self.sources
            .register_document_version(&r.source, &r.revision, &epochs(), || true)
            .unwrap()
    }
}
fn body(n: usize) -> String {
    format!(
        "灯塔项目预算为{n}万元。文件需要保留凭证、项目名称、审核范围和采购清单。每一版保留原始资料，不把文件修改时间当作发生时间，也不将文件名中的最终版解释成已被采用。本段为明确编写的模块测试文字，用于核对候选关系和来源修订。"
    )
}
#[test]
fn actual_batch_metadata_keeps_five_versions_and_disordered_mtime_without_business_time_promotion()
{
    let temp = tempfile::tempdir().unwrap();
    let f = Setup::open(temp.path());
    let records: Vec<_> = (1..=5)
        .map(|n| f.record(&format!("项目/预算_v{n}.txt"), &body(n), UseScope::LongTerm))
        .collect();
    let dates = [10, 1, 8, 2, 5];
    let files: Vec<_> = records
        .iter()
        .enumerate()
        .map(|(i, r)| BatchFileSelection {
            id: RunId::new(),
            name: r.display_name.clone(),
            bytes: r.content_bytes,
            format: "txt".into(),
            sha256: r.content_sha256.clone(),
            modified_at: Some(at(dates[i])),
            aliases: vec![],
        })
        .collect();
    let selection = BatchSelection {
        id: RunId::new(),
        files: files.clone(),
        candidate_files: 5,
        duplicate_files: 0,
        issues: vec![],
        truncated: false,
        total_bytes: records.iter().map(|r| r.content_bytes).sum(),
        expires_in_seconds: 600,
    };
    let refs: Vec<_> = records.iter().map(|r| r.source.clone()).collect();
    f.batches
        .begin(
            &selection,
            &refs,
            ImportPurpose::Background,
            epochs(),
            at(15).utc.timestamp_millis(),
        )
        .unwrap();
    let mut parsed = vec![];
    for (i, r) in records.into_iter().enumerate() {
        let r = f.parsed(r, &body(i + 1));
        assert!(f.register(&r));
        parsed.push(r);
    }
    let snapshot = f.sources.document_versions(&refs, || true).unwrap();
    assert_eq!(snapshot.members.len(), 5);
    assert_eq!(snapshot.relations.len(), 10);
    assert!(snapshot.complete);
    for (i, r) in parsed.iter().enumerate() {
        let member = snapshot
            .members
            .iter()
            .find(|m| m.source == r.source)
            .unwrap();
        assert_eq!(member.modified_at, Some(at(dates[i])));
        assert_eq!(member.embedded_history, HistoryAvailability::Unknown);
        assert!(matches!(
            f.sources
                .current(&r.source, &UseScope::LongTerm)
                .unwrap()
                .time
                .occurred,
            OccurrenceTime::Unknown { .. }
        ));
    }
}
#[test]
fn cached_reads_are_idempotent_and_new_parsed_revisions_invalidate_old_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let f = Setup::open(temp.path());
    let r = f.parsed(
        f.record("预算_v1.txt", &body(1), UseScope::LongTerm),
        &body(1),
    );
    assert!(f.register(&r));
    let before = f.db.memory_seq().unwrap();
    assert!(!f.register(&r));
    assert_eq!(f.db.memory_seq().unwrap(), before);
    let newer = f.republish(&r, &body(2));
    let old = f
        .sources
        .document_versions(std::slice::from_ref(&r.source), || true)
        .unwrap();
    assert!(old.members.is_empty());
    assert!(!old.complete);
    assert_eq!(old.unindexed_sources, vec![r.source.clone()]);
    assert!(
        f.sources
            .register_document_version(&r.source, &r.revision, &epochs(), || true)
            .is_err()
    );
    assert!(f.register(&newer));
    let current = f.sources.document_versions(&[r.source], || true).unwrap();
    assert_eq!(current.members[0].revision, newer.revision);
}
#[test]
fn equality_crosses_filename_changes_without_canonical_business_merger() {
    let temp = tempfile::tempdir().unwrap();
    let f = Setup::open(temp.path());
    let text = body(1);
    let a = f.parsed(f.record("预算_v1.txt", &text, UseScope::LongTerm), &text);
    let b = f.parsed(f.record("另一个名字.txt", &text, UseScope::LongTerm), &text);
    f.register(&a);
    f.register(&b);
    let snapshot = f
        .sources
        .document_versions(std::slice::from_ref(&a.source), || true)
        .unwrap();
    assert_eq!(snapshot.members.len(), 2);
    assert_eq!(snapshot.relations[0].kind, RelationKind::IdenticalBytes);
    assert_ne!(snapshot.members[0].source, snapshot.members[1].source);
}
#[test]
fn permissions_text_retention_and_run_only_scope_gate_index_and_queries() {
    let temp = tempfile::tempdir().unwrap();
    let f = Setup::open(temp.path());
    let a = f.parsed(
        f.record("预算_v1.txt", &body(1), UseScope::LongTerm),
        &body(1),
    );
    let b = f.parsed(
        f.record("预算_v2.txt", &body(2), UseScope::LongTerm),
        &body(2),
    );
    f.register(&a);
    f.register(&b);
    f.denied.lock().unwrap().insert(b.source.idempotency_key());
    let snapshot = f
        .sources
        .document_versions(std::slice::from_ref(&a.source), || true)
        .unwrap();
    assert_eq!(snapshot.members.len(), 1);
    assert!(snapshot.relations.is_empty());
    assert!(f.sources.document_versions(&[b.source], || true).is_err());
    f.persist.store(false, Ordering::SeqCst);
    assert!(
        f.sources
            .register_document_version(&a.source, &a.revision, &epochs(), || true)
            .is_err()
    );
    f.persist.store(true, Ordering::SeqCst);
    f.text.store(false, Ordering::SeqCst);
    assert!(
        f.sources
            .document_versions(std::slice::from_ref(&a.source), || true)
            .is_err()
    );
    f.text.store(true, Ordering::SeqCst);
    let temporary = f.parsed(
        f.record(
            "临时_v1.txt",
            &body(3),
            UseScope::RunOnly {
                run_id: RunId::new(),
            },
        ),
        &body(3),
    );
    assert!(
        f.sources
            .register_document_version(&temporary.source, &temporary.revision, &epochs(), || true)
            .is_err()
    );
    f.allow.store(false, Ordering::SeqCst);
    assert!(f.sources.document_versions(&[a.source], || true).is_err());
}
#[test]
fn deletion_purges_index_names_and_old_inputs_cannot_recreate_it() {
    let temp = tempfile::tempdir().unwrap();
    let f = Setup::open(temp.path());
    let r = f.parsed(
        f.record("PRIVATE_VERSION_NAME_v1.txt", &body(1), UseScope::LongTerm),
        &body(1),
    );
    f.register(&r);
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![r.source.clone()],
            purpose: "controlled-source-deletion".into(),
        },
        targets: vec![r.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    assert!(f.sources.apply(&command).unwrap().complete);
    let count: i64=f.db.read_view().query(|c|c.query_row("SELECT (SELECT count(*) FROM ing_document_version_inputs)+(SELECT count(*) FROM ing_document_version_names)",[],|r|r.get(0))).unwrap();
    assert_eq!(count, 0);
    assert!(
        f.sources
            .register_document_version(&r.source, &r.revision, &epochs(), || true)
            .is_err()
    );
}
#[test]
fn one_large_text_unit_is_sampled_instead_of_becoming_a_fake_empty_or_full_result() {
    let temp = tempfile::tempdir().unwrap();
    let f = Setup::open(temp.path());
    let text = "明确编写的模块边界文字与预算信息。".repeat(10000);
    let r = f.parsed(
        f.record("大型预算_v1.txt", &text, UseScope::LongTerm),
        &text,
    );
    assert!(f.register(&r));
    let snapshot = f.sources.document_versions(&[r.source], || true).unwrap();
    assert_eq!(snapshot.members.len(), 1);
    assert!(!snapshot.members[0].text_complete);
}
