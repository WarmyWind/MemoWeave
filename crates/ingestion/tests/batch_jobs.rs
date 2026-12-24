use memoweave_domain::*;
use memoweave_ingestion::{ImportPurpose, batch_jobs::*, import_selection::*};
use memoweave_storage::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn open(path: &std::path::Path, gate: Arc<AtomicBool>) -> (Storage, BatchJobs) {
    let mut registry = MigrationRegistry::default();
    for m in [
        memoweave_ingestion::migration(),
        memoweave_ingestion::binary_retention_migration(),
        memoweave_ingestion::canonical_links::canonical_links_migration(),
        memoweave_ingestion::lifecycle_migration(),
        memoweave_ingestion::reassessment_migration(),
        batch_jobs_migration(),
    ] {
        registry.register(m).unwrap();
    }
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([3; 16]), [7; 32]);
    let db = Storage::open(path.join("test.db"), key.database_key().unwrap(), &registry).unwrap();
    let jobs = BatchJobs::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(move |_| gate.load(Ordering::SeqCst)),
    );
    (db, jobs)
}
fn selection(n: usize) -> (BatchSelection, Vec<SourceRef>) {
    let files = (0..n)
        .map(|i| BatchFileSelection {
            id: RunId::new(),
            name: format!("explicit-fixture-{i}.md"),
            bytes: 1,
            format: "markdown".into(),
            sha256: format!("{i:064x}"),
            modified_at: None,
            aliases: vec![],
        })
        .collect();
    (
        BatchSelection {
            id: RunId::new(),
            files,
            candidate_files: n as u32,
            duplicate_files: 0,
            issues: vec![],
            truncated: false,
            total_bytes: n as u64,
            expires_in_seconds: 600,
        },
        (0..n)
            .map(|_| SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            })
            .collect(),
    )
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}

fn receipt_fixture(path: &std::path::Path, gate: Arc<AtomicBool>) -> (Storage, BatchJobs, Arc<memoweave_ingestion::SourceStore>) {
    let (db, jobs) = open(path, gate.clone());
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([3; 16]), [7; 32]);
    let sources = Arc::new(memoweave_ingestion::SourceStore::new(db.module_writer("ING").unwrap(), db.read_view(),
        Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()), Arc::new(move |_, _| gate.load(Ordering::SeqCst))));
    (db, jobs, sources)
}
fn terminal_native_receipt(store: &memoweave_ingestion::SourceStore, purpose: ImportPurpose, native: bool) -> memoweave_ingestion::SourceRecord {
    use memoweave_ingestion::*;
    use memoweave_policy::{Channel, Resource, UseScope};
    use sha2::{Digest, Sha256};
    let bytes = b"Explicit terminal source receipt control.";
    let at = TimeMark { utc: chrono::DateTime::parse_from_rfc3339("2026-11-01T02:00:00Z").unwrap().to_utc(), original_timezone: "Asia/Shanghai".into(), uncertainty_ms: 0 };
    let source = SourceRef { device_id: DeviceId::new(), stream_id: StreamId::new(), sequence: 1 };
    let pending = Availability::Unavailable { reason: UnavailableReason::Pending };
    let record = store.accept(SourceRecord {
        schema_version: 1, source: source.clone(), revision: RevisionRef { entity_id: EntityId::new(), revision_id: RevisionId::new(), number: 1 },
        kind: SourceKind::ImportedDocument, resource: Resource { channel: Channel::File, id: if native { format!("root-import-{}", source.stream_id) } else { "different-producer-control".into() } },
        display_name: "explicit-receipt-control.md".into(), mime_type: "text/markdown".into(), content_sha256: format!("{:x}", Sha256::digest(bytes)), content_bytes: bytes.len() as u64,
        time: TemporalContext { occurred: OccurrenceTime::Unknown { reason: UnknownTimeReason::NotProvided }, captured_at: at.clone(), received_at: at.clone(), recorded_at: at, valid: None, monotonic: None },
        provenance: None, purpose, use_scope: UseScope::LongTerm, availability: SourceAvailability { raw: Availability::Available, transcript: pending.clone(), excerpt: pending.clone(), image: pending },
        processing: ProcessingState::Received, lifecycle: SourceLifecycle::Active, epochs: epochs(),
    }, bytes).unwrap();
    store.publish_representation(&record.source, &record.revision, RepresentationView { source: record.source.clone(), revision: record.revision.clone(),
        units: vec![ParsedUnit { unit: DocumentUnit::Text, text: String::from_utf8(bytes.to_vec()).unwrap(), audio_range: None }], gaps: vec![], audio_layout: None, image_layout: None, extensions: vec![] }, false).unwrap()
}

#[test]
fn recovered_receipt_is_idempotent_preserves_source_and_cold_reopens_with_unknown_operation_fields() {
    use memoweave_policy::UseScope;
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (id, record) = {
        let (db, jobs, sources) = receipt_fixture(dir.path(), allowed.clone());
        let record = terminal_native_receipt(&sources, ImportPurpose::Background, true);
        assert_eq!(jobs.recover_native_receipts(&sources, &epochs(), |_| true).unwrap(), 1);
        let id = jobs.ids().unwrap()[0];
        let batch = jobs.get(id).unwrap();
        assert!(batch.receipt_recovered && jobs.overview(id).unwrap().receipt_recovered);
        assert_eq!(batch.created_ms, record.time.recorded_at.utc.timestamp_millis());
        assert!(batch.items[0].result.is_none());
        assert!(batch.items[0].metadata.as_ref().unwrap().modified_at.is_none());
        assert_eq!(batch.items[0].state, BatchItemState::Parsed);
        assert_eq!(sources.current(&record.source, &UseScope::LongTerm).unwrap().revision, record.revision);
        assert!(matches!(sources.current(&record.source, &UseScope::LongTerm).unwrap().time.occurred, OccurrenceTime::Unknown { .. }));
        let seq = db.memory_seq().unwrap();
        assert_eq!(jobs.recover_native_receipts(&sources, &epochs(), |_| true).unwrap(), 0);
        assert_eq!(db.memory_seq().unwrap(), seq);
        (id, record)
    };
    let (_db, jobs, sources) = receipt_fixture(dir.path(), allowed);
    assert_eq!(jobs.ids().unwrap(), vec![id]);
    assert_eq!(jobs.get(id).unwrap().items[0].source, record.source);
    assert_eq!(sources.display_raw_bytes(&record.source, &UseScope::LongTerm).unwrap().as_slice(), b"Explicit terminal source receipt control.");
}

#[test]
fn receipt_recovery_requires_current_source_and_resource_permission_and_never_promotes_other_producers() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_db, jobs, sources) = receipt_fixture(dir.path(), allowed.clone());
    let native = terminal_native_receipt(&sources, ImportPurpose::Template, true);
    terminal_native_receipt(&sources, ImportPurpose::Background, false);
    assert_eq!(jobs.recover_native_receipts(&sources, &epochs(), |_| false).unwrap(), 0);
    allowed.store(false, Ordering::SeqCst);
    assert_eq!(jobs.recover_native_receipts(&sources, &epochs(), |_| true).unwrap(), 0);
    allowed.store(true, Ordering::SeqCst);
    assert_eq!(jobs.recover_native_receipts(&sources, &epochs(), |_| true).unwrap(), 1);
    let recovered = jobs.get(jobs.ids().unwrap()[0]).unwrap();
    assert_eq!(recovered.purpose, ImportPurpose::Template);
    assert_eq!(recovered.items[0].source, native.source);
}

#[test]
fn receipt_recovery_revocation_at_commit_rolls_back_metadata_and_receipt() {
    use std::sync::atomic::AtomicUsize;
    let dir = tempfile::tempdir().unwrap();
    let (_db, jobs, sources) = receipt_fixture(dir.path(), Arc::new(AtomicBool::new(true)));
    terminal_native_receipt(&sources, ImportPurpose::Background, true);
    let checks = AtomicUsize::new(0);
    assert!(jobs.recover_native_receipts(&sources, &epochs(), |_| checks.fetch_add(1, Ordering::SeqCst) < 2).is_err());
    assert!(checks.load(Ordering::SeqCst) >= 3);
    assert!(jobs.ids().unwrap().is_empty());
    assert_eq!(jobs.recover_native_receipts(&sources, &epochs(), |_| true).unwrap(), 1);
}
#[test]
fn twenty_completed_items_and_unacknowledged_bytes_survive_a_real_database_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (s, sources) = selection(100);
    {
        let (_db, jobs) = open(dir.path(), allowed.clone());
        let b = jobs
            .begin(
                &s,
                &sources,
                ImportPurpose::Background,
                epochs(),
                1794700000000,
            )
            .unwrap();
        assert!(
            b.items
                .iter()
                .all(|i| i.state == BatchItemState::AwaitingBytes)
        );
        for i in 0..21 {
            let b = jobs.get(s.id).unwrap();
            jobs.transition(
                &b,
                b.items[i].id,
                BatchItemState::AwaitingBytes,
                BatchItemState::Queued,
                None,
            )
            .unwrap();
            let b = jobs.get(s.id).unwrap();
            jobs.transition(
                &b,
                b.items[i].id,
                BatchItemState::Queued,
                BatchItemState::Running,
                None,
            )
            .unwrap();
            if i < 20 {
                let b = jobs.get(s.id).unwrap();
                jobs.transition(
                    &b,
                    b.items[i].id,
                    BatchItemState::Running,
                    BatchItemState::Parsed,
                    Some(BatchItemResult {
                        revision: RevisionRef {
                            entity_id: EntityId::new(),
                            revision_id: RevisionId::new(),
                            number: 2,
                        },
                        units: 1,
                        gaps: 0,
                        processing_ms: 4,
                        gap_reasons: vec![],
                    }),
                )
                .unwrap();
            }
        }
    }
    let (_db, jobs) = open(dir.path(), allowed);
    let b = jobs.get(s.id).unwrap();
    assert_eq!(
        b.items
            .iter()
            .filter(|i| i.state == BatchItemState::Parsed)
            .count(),
        20
    );
    assert_eq!(
        b.items
            .iter()
            .filter(|i| i.state == BatchItemState::Running)
            .count(),
        1
    );
    assert_eq!(
        b.items
            .iter()
            .filter(|i| i.state == BatchItemState::AwaitingBytes)
            .count(),
        79
    );
    assert!(
        b.items
            .iter()
            .take(20)
            .all(|i| i.attempt == 1 && i.result.is_some())
    );
    jobs.transition(
        &b,
        b.items[20].id,
        BatchItemState::Running,
        BatchItemState::Queued,
        None,
    )
    .unwrap();
    let b = jobs.get(s.id).unwrap();
    jobs.transition(
        &b,
        b.items[21].id,
        BatchItemState::AwaitingBytes,
        BatchItemState::MissingInput,
        None,
    )
    .unwrap();
    assert_eq!(
        jobs.get(s.id).unwrap().items[21].state,
        BatchItemState::MissingInput
    );
}
#[test]
fn concurrent_claims_cancellation_and_revocation_cannot_publish_fake_completion() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_db, jobs) = open(dir.path(), allowed.clone());
    let (s, sources) = selection(2);
    let b = jobs
        .begin(
            &s,
            &sources,
            ImportPurpose::Template,
            epochs(),
            1794700000000,
        )
        .unwrap();
    assert!(
        jobs.transition(
            &b,
            b.items[0].id,
            BatchItemState::AwaitingBytes,
            BatchItemState::Parsed,
            None
        )
        .is_err()
    );
    jobs.transition(
        &b,
        b.items[0].id,
        BatchItemState::AwaitingBytes,
        BatchItemState::Queued,
        None,
    )
    .unwrap();
    assert!(
        jobs.transition(
            &b,
            b.items[1].id,
            BatchItemState::AwaitingBytes,
            BatchItemState::Queued,
            None
        )
        .is_err()
    );
    // Original stale snapshot must still cancel after a concurrent transition.
    jobs.cancel(&b).unwrap();
    let b = jobs.get(s.id).unwrap();
    assert!(b.cancelled && b.items.iter().all(|i| i.state == BatchItemState::Cancelled));
    assert!(
        jobs.transition(
            &b,
            b.items[0].id,
            BatchItemState::Queued,
            BatchItemState::Running,
            None
        )
        .is_err()
    );
    allowed.store(false, Ordering::SeqCst);
    assert!(jobs.get(s.id).is_err());
    assert!(jobs.cancel(&b).is_err());
    allowed.store(true, Ordering::SeqCst);
    assert!(
        jobs.get(s.id)
            .unwrap()
            .items
            .iter()
            .all(|i| i.result.is_none())
    );
}
#[test]
fn incomplete_or_unbounded_manifests_and_duplicate_sources_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (_db, jobs) = open(dir.path(), Arc::new(AtomicBool::new(true)));
    let (s, sources) = selection(2);
    assert!(
        jobs.begin(&s, &sources[..1], ImportPurpose::Background, epochs(), 1)
            .is_err()
    );
    assert!(
        jobs.begin(
            &s,
            &[sources[0].clone(), sources[0].clone()],
            ImportPurpose::Background,
            epochs(),
            1
        )
        .is_err()
    );
    assert!(
        jobs.begin(&s, &sources, ImportPurpose::ThisRun, epochs(), 1)
            .is_err()
    );
    let mut invalid = s.clone();
    invalid.files[0].name = "../escape.md".into();
    assert!(
        jobs.begin(&invalid, &sources, ImportPurpose::Background, epochs(), 1)
            .is_err()
    );
    assert!(jobs.ids().unwrap().is_empty());
}

#[test]
fn structured_gap_reasons_persist_across_database_reopen_and_legacy_rows_deserialize_cleanly() {
    use memoweave_ingestion::ImportGapReason;
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (s, sources) = selection(2);
    {
        let (db, jobs) = open(dir.path(), allowed.clone());
        let _b = jobs
            .begin(&s, &sources, ImportPurpose::Background, epochs(), 1794700001000)
            .unwrap();
        for idx in 0..2 {
            let b = jobs.get(s.id).unwrap();
            jobs.transition(
                &b,
                b.items[idx].id,
                BatchItemState::AwaitingBytes,
                BatchItemState::Queued,
                None,
            )
            .unwrap();
            let b = jobs.get(s.id).unwrap();
            jobs.transition(
                &b,
                b.items[idx].id,
                BatchItemState::Queued,
                BatchItemState::Running,
                None,
            )
            .unwrap();
        }
        let b = jobs.get(s.id).unwrap();
        let reason = ImportGapReason {
            code: "scanned_or_blank_pdf_page".into(),
            label: "部分 PDF 页面为纯图或空白页".into(),
            detail: Some("第 3 页为纯图/空白页".into()),
            count: 1,
            severity: "warning".into(),
        };
        jobs.transition(
            &b,
            b.items[0].id,
            BatchItemState::Running,
            BatchItemState::Partial,
            Some(BatchItemResult {
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 2,
                },
                units: 4,
                gaps: 1,
                processing_ms: 12,
                gap_reasons: vec![reason],
            }),
        )
        .unwrap();
        // Simulate a legacy row written before gap_reasons existed.
        let b = jobs.get(s.id).unwrap();
        jobs.transition(
            &b,
            b.items[1].id,
            BatchItemState::Running,
            BatchItemState::Partial,
            Some(BatchItemResult {
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 2,
                },
                units: 2,
                gaps: 1,
                processing_ms: 8,
                gap_reasons: vec![],
            }),
        )
        .unwrap();
        // Verify legacy JSON without gap_reasons deserializes cleanly.
        let legacy_json = serde_json::json!({
            "revision": {
                "entity_id": EntityId::new(),
                "revision_id": RevisionId::new(),
                "number": 2
            },
            "units": 2,
            "gaps": 1,
            "processing_ms": 8
        });
        let parsed_legacy: BatchItemResult = serde_json::from_value(legacy_json).unwrap();
        assert!(parsed_legacy.gap_reasons.is_empty());
        drop(db);
    }
    let (_db, jobs) = open(dir.path(), allowed);
    let reopened = jobs.get(s.id).unwrap();
    assert_eq!(reopened.items[0].gap_reasons.len(), 1);
    assert_eq!(
        reopened.items[0].gap_reasons[0].code,
        "scanned_or_blank_pdf_page"
    );
    assert_eq!(
        reopened.items[0].gap_reasons[0].detail.as_deref(),
        Some("第 3 页为纯图/空白页")
    );
    assert_eq!(
        reopened.items[0].result.as_ref().unwrap().gap_reasons,
        reopened.items[0].gap_reasons
    );
    assert!(reopened.items[1].gap_reasons.is_empty());
}

fn complete_single_item_batch(jobs: &BatchJobs, batch_id: RunId) {
    let b = jobs.get(batch_id).unwrap();
    let item_id = b.items[0].id;
    jobs.transition(
        &b,
        item_id,
        BatchItemState::AwaitingBytes,
        BatchItemState::Queued,
        None,
    )
    .unwrap();
    let b = jobs.get(batch_id).unwrap();
    jobs.transition(
        &b,
        item_id,
        BatchItemState::Queued,
        BatchItemState::Running,
        None,
    )
    .unwrap();
    let b = jobs.get(batch_id).unwrap();
    jobs.transition(
        &b,
        item_id,
        BatchItemState::Running,
        BatchItemState::Parsed,
        Some(BatchItemResult {
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 2,
            },
            units: 1,
            gaps: 0,
            processing_ms: 1,
            gap_reasons: vec![],
        }),
    )
    .unwrap();
}

#[test]
fn rolling_terminal_batches_exceeding_64_succeeds_while_active_cap_still_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let (_db, jobs) = open(dir.path(), Arc::new(AtomicBool::new(true)));

    // 1. Create and complete 75 batches sequentially: must roll past 64 cleanly without batch_history_full.
    let mut created_ids = Vec::new();
    for idx in 0..75i64 {
        let (sel, sources) = selection(1);
        let batch = jobs
            .begin(
                &sel,
                &sources,
                ImportPurpose::Background,
                epochs(),
                1_794_700_000_000 + idx,
            )
            .unwrap_or_else(|e| panic!("batch {idx} failed unexpectedly: {e:?}"));
        if idx % 3 == 0 {
            jobs.cancel(&batch).unwrap();
        } else {
            complete_single_item_batch(&jobs, batch.id);
        }
        created_ids.push(batch.id);
    }

    let listed = jobs.ids().unwrap();
    assert_eq!(listed.len(), 64);
    // Newest batch must be first; oldest 11 terminal batches must have been pruned.
    assert_eq!(listed[0], *created_ids.last().unwrap());
    for old_id in &created_ids[..11] {
        assert!(!jobs.contains(*old_id).unwrap());
    }
    for kept_id in &created_ids[11..] {
        assert!(jobs.contains(*kept_id).unwrap());
    }

    // 2. Now enqueue 64 concurrent in-flight batches: all 64 must succeed (pruning all prior terminal batches).
    let mut active_ids = Vec::new();
    for idx in 0..64i64 {
        let (sel, sources) = selection(1);
        let batch = jobs
            .begin(
                &sel,
                &sources,
                ImportPurpose::Background,
                epochs(),
                1_794_700_100_000 + idx,
            )
            .unwrap_or_else(|e| panic!("active batch {idx} failed unexpectedly: {e:?}"));
        active_ids.push(batch.id);
    }
    assert_eq!(jobs.ids().unwrap().len(), 64);

    // 3. A 65th concurrent in-flight batch must STILL be rejected by the 64-active cap.
    let (sel_over, sources_over) = selection(1);
    assert!(
        jobs.begin(
            &sel_over,
            &sources_over,
            ImportPurpose::Background,
            epochs(),
            1_794_700_200_000,
        )
        .is_err(),
        "65th concurrent in-flight batch must be rejected"
    );

    // 4. Completing a single active batch immediately frees a slot for the next batch without pruning other active ones.
    complete_single_item_batch(&jobs, active_ids[0]);
    let (sel_next, sources_next) = selection(1);
    let next_batch = jobs
        .begin(
            &sel_next,
            &sources_next,
            ImportPurpose::Background,
            epochs(),
            1_794_700_200_001,
        )
        .unwrap();
    assert!(!jobs.contains(active_ids[0]).unwrap());
    for still_active in &active_ids[1..] {
        assert!(jobs.contains(*still_active).unwrap());
    }
    assert_eq!(jobs.ids().unwrap()[0], next_batch.id);
}
