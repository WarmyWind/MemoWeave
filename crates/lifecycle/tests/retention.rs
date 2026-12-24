//! Actual SQLCipher/ING/MEM ports, controlled clocks and declared semantic
//! truth. These tests do not measure OCR/ASR or physical-phone power.
#[path = "../../memory/tests/common/mod.rs"]
mod fixture;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_lifecycle::{retention::*, temporary_scope::*, *};
use memoweave_memory::*;
use memoweave_policy::UseScope;
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI64, Ordering},
};

fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn database(path: &std::path::Path) -> (Storage, ProfileKey) {
    let mut r = MigrationRegistry::default();
    for m in [
        memoweave_lifecycle::migration(),
        portable_migration(),
        retention_migration(),
        temporary_scope_migration(),
        text_cleanup_receipts_migration(),
        retention_history_migration(),
        text_cleanup_schedule_migration(),
        retention_devices_migration(),
        memoweave_ingestion::migration(),
        binary_retention_migration(),
        memoweave_ingestion::canonical_links::canonical_links_migration(),
        memoweave_ingestion::lifecycle_migration(),
        memoweave_memory::migration(),
        memoweave_memory::lifecycle::lifecycle_migration(),
        proposal_migration(),
    ] {
        r.register(m).unwrap();
    }
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([131; 16]), [132; 32]);
    (
        Storage::open(path.join("main.db"), key.database_key().unwrap(), &r).unwrap(),
        key,
    )
}
fn retention(db: &Storage, now: Arc<AtomicI64>) -> Arc<RetentionStore> {
    Arc::new(
        RetentionStore::new(
            db.module_writer("LIF").unwrap(),
            db.read_view(),
            Arc::new(move || now.load(Ordering::SeqCst)),
            Arc::new(|| true),
        )
        .unwrap(),
    )
}
fn source_ref() -> SourceRef {
    SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    }
}
fn registration(
    key: &str,
    class: RetentionClass,
    anchor_ms: i64,
    sources: Vec<SourceRef>,
) -> RetentionRegistration {
    RetentionRegistration {
        key: key.into(),
        owner: "MEM".into(),
        class,
        anchor_ms,
        explicit_until_ms: None,
        sources,
        derived_keys: vec![],
    }
}
fn inventory(sources: Vec<SourceRef>) -> ScopeInventory {
    ScopeInventory {
        revision: 1,
        epochs: epochs(),
        sources: sources
            .iter()
            .map(|s| SourceMembership {
                source: s.clone(),
                use_scope: Some(UseScope::LongTerm),
                canonical_group: s.idempotency_key(),
                event_ids: vec![],
            })
            .collect(),
        copies: vec![
            CopyRecord {
                id: RunId::new(),
                kind: CopyKind::PairedDevice {
                    device_id: DeviceId::new(),
                    online: false,
                },
                sources: sources.clone(),
            },
            CopyRecord {
                id: RunId::new(),
                kind: CopyKind::ManagedBackup,
                sources,
            },
        ],
    }
}

#[test]
fn restored_retention_preserves_both_deadline_caps_and_is_cold_replayable() {
    let directory = tempfile::tempdir().unwrap();
    let (db, _) = database(directory.path());
    let anchor = fixture::at(1).utc.timestamp_millis();
    let clock = Arc::new(AtomicI64::new(anchor + DAY_MS));
    let store = retention(&db, clock.clone());
    let short = source_ref();
    let long = source_ref();
    let entry = |source: SourceRef, days: i64| RetentionEntry {
        registration: registration(
            &source_text_key(&source),
            RetentionClass::WorkText,
            anchor,
            vec![source],
        ),
        deadline_ms: anchor + days * DAY_MS,
        cleaned: false,
    };
    let entries = vec![entry(short.clone(), 10), entry(long.clone(), 365)];
    let seq = db.memory_seq().unwrap();
    assert!(
        store
            .restore_batch(entries.clone(), epochs(), || false)
            .is_err()
    );
    assert_eq!(db.memory_seq().unwrap(), seq);
    let saved = store
        .restore_batch(entries.clone(), epochs(), || true)
        .unwrap();
    assert_eq!(saved[0].deadline_ms, entries[0].deadline_ms);
    assert_eq!(
        saved[1].deadline_ms,
        anchor + i64::from(RetentionPolicy::default().work_days) * DAY_MS
    );
    assert_eq!(db.memory_seq().unwrap(), seq + 1);
    drop(store);
    drop(db);
    let (cold, _) = database(directory.path());
    let store = retention(&cold, clock.clone());
    assert_eq!(
        store.restore_batch(entries, epochs(), || true).unwrap(),
        saved
    );
    assert_eq!(cold.memory_seq().unwrap(), seq + 1);
    clock.store(anchor + 10 * DAY_MS, Ordering::SeqCst);
    assert!(!store.allows(&source_text_key(&short)));
    assert!(store.allows(&source_text_key(&long)));
    println!(
        "LIF_INHERITED_RETENTION source_cap_days=10 receiver_cap_days={} expired_source_hidden=true independent_source_remains=true cold_retry_commits=0",
        RetentionPolicy::default().work_days
    );
}

#[test]
fn local_text_receipts_require_committed_ingestion_and_exact_deadlines_across_restart() {
    use TextCleanupOwner::{
        Execution, Identity, Ingestion, IngestionDependencies, Memory, MemoryDependencies, Procedures, Reports, Retrieval,
        RetrievalDependencies, Tasks, Understanding, UnderstandingDependencies,
    };
    let directory = tempfile::tempdir().unwrap();
    let (database, _) = database(directory.path());
    let start = fixture::at(1).utc.timestamp_millis();
    let now = Arc::new(AtomicI64::new(start + 60 * DAY_MS));
    let store = retention(&database, now.clone());
    let sources = [source_ref(), source_ref()];
    let registrations = sources
        .iter()
        .map(|source| RetentionRegistration {
            key: source_text_key(source),
            owner: "ING".into(),
            class: RetentionClass::WorkText,
            anchor_ms: start,
            explicit_until_ms: None,
            sources: vec![source.clone()],
            derived_keys: vec![],
        })
        .collect();
    store.register_batch(registrations, epochs()).unwrap();
    let inventory = inventory(sources.to_vec());
    let preview = store.preview_shorten(RunId::new(), 30, &inventory).unwrap();
    let operation = preview.preview().operation;
    let entries = &preview.preview().impact.entries;
    assert_eq!(entries.len(), 2);
    assert!(
        store
            .record_text_cleanup(Ingestion, entries, epochs(), &|| true)
            .is_err()
    );
    store.apply_shorten(&preview, &inventory, &|| true).unwrap();
    assert!(
        store
            .record_text_cleanup(Understanding, entries, epochs(), &|| true)
            .is_err()
    );
    assert!(store.text_cleanup_receipts(entries).unwrap().is_empty());
    store
        .record_text_cleanup(Ingestion, entries, epochs(), &|| true)
        .unwrap();
    store
        .record_text_cleanup(Retrieval, &entries[..1], epochs(), &|| true)
        .unwrap();
    let calls = std::cell::Cell::new(0);
    assert!(
        store
            .record_text_cleanup(Memory, entries, epochs(), &|| {
                calls.set(calls.get() + 1);
                calls.get() < 3
            })
            .is_err()
    );
    assert_eq!(calls.get(), 3);
    store
        .record_text_cleanup(Understanding, entries, epochs(), &|| true)
        .unwrap();
    let expected = store.text_cleanup_receipts(entries).unwrap();
    assert_eq!(
        expected[&entries[0].registration.key],
        [Ingestion, Retrieval, Understanding].into()
    );
    assert_eq!(
        expected[&entries[1].registration.key],
        [Ingestion, Understanding].into()
    );
    let before = database.memory_seq().unwrap();
    let reversed = entries.iter().rev().cloned().collect::<Vec<_>>();
    store
        .record_text_cleanup(Understanding, &reversed, epochs(), &|| true)
        .unwrap();
    assert_eq!(database.memory_seq().unwrap(), before);
    drop(store);
    drop(database);
    let (database, _) = self::database(directory.path());
    let cold = retention(&database, now);
    assert_eq!(cold.text_cleanup_receipts(entries).unwrap(), expected);
    let status = cold.retention_operation(operation).unwrap().unwrap();
    assert_eq!((status.work_days, status.text_records), (30, 2));
    assert!(
        status.pending_text && !status.pending_other_records && status.completed_local.is_empty()
    );
    assert_eq!(cold.due(10).unwrap().len(), 2);
    cold.record_text_cleanup(Memory, &entries[..1], epochs(), &|| true)
        .unwrap();
    // An older database may already contain the four direct receipts.
    assert_eq!(cold.pending_text_cleanup_page(None, 32).unwrap().len(), 2);
    assert!(
        cold.record_text_cleanup(RetrievalDependencies, &entries[..1], epochs(), &|| true)
            .is_err()
    );
    cold.record_text_cleanup(IngestionDependencies, &entries[..1], epochs(), &|| true)
        .unwrap();
    assert_eq!(cold.pending_text_cleanup_page(None, 32).unwrap().len(), 2);
    cold.record_text_cleanup(RetrievalDependencies, &entries[..1], epochs(), &|| true)
        .unwrap();
    assert_eq!(cold.pending_text_cleanup_page(None, 32).unwrap().len(), 2);
    assert_eq!(
        cold.pending_text_cleanup_page_for(
            None,
            32,
            &[
                Ingestion,
                IngestionDependencies,
                Retrieval,
                RetrievalDependencies
            ]
        )
        .unwrap(),
        entries[1..]
    );
    cold.record_text_cleanup(MemoryDependencies, &entries[..1], epochs(), &|| true)
        .unwrap();
    assert_eq!(cold.pending_text_cleanup_page(None, 32).unwrap().len(), 2);
    assert!(
        cold.record_text_cleanup(Tasks, &entries[..1], epochs(), &|| true)
            .is_err()
    );
    cold.record_text_cleanup(UnderstandingDependencies, &entries[..1], epochs(), &|| true)
        .unwrap();
    assert_eq!(cold.pending_text_cleanup_page(None, 32).unwrap().len(), 2);
    cold.record_text_cleanup(Tasks, &entries[..1], epochs(), &|| true)
        .unwrap();
    cold.record_text_cleanup(Reports, &entries[..1], epochs(), &|| true)
        .unwrap();
    assert_eq!(cold.pending_text_cleanup_page(None, 32).unwrap().len(), 2);
    cold.record_text_cleanup(Procedures, &entries[..1], epochs(), &|| true)
        .unwrap();
    assert_eq!(cold.pending_text_cleanup_page(None, 32).unwrap().len(), 2);
    cold.record_text_cleanup(Identity, &entries[..1], epochs(), &|| true)
        .unwrap();
    cold.record_text_cleanup(Execution, &entries[..1], epochs(), &|| true)
        .unwrap();
    assert_eq!(
        cold.pending_text_cleanup_page(None, 32).unwrap(),
        entries[1..]
    );
    let tighter = cold.preview_shorten(RunId::new(), 20, &inventory).unwrap();
    cold.apply_shorten(&tighter, &inventory, &|| true).unwrap();
    assert!(cold.text_cleanup_receipts(entries).unwrap().is_empty());
    assert!(
        cold.text_cleanup_receipts(&tighter.preview().impact.entries)
            .unwrap()
            .is_empty()
    );
    assert!(
        entries
            .iter()
            .all(|entry| !cold.allows(&entry.registration.key))
    );
    let latest = &tighter.preview().impact.entries;
    for step in TextCleanupOwner::STEPS {
        cold.record_text_cleanup(step, latest, epochs(), &|| true)
            .unwrap();
    }
    let history = cold.recent_retention_operations(10).unwrap();
    assert_eq!(
        history.iter().map(|s| s.work_days).collect::<Vec<_>>(),
        [20, 30]
    );
    assert!(
        history
            .iter()
            .all(|s| !s.pending_text && s.completed_local == TextCleanupOwner::OWNERS)
    );
    println!(
        "LIF_TEXT_RECEIPTS exact_entries=2 refusal_before_ingestion=true revoked_commit_rolled_back=true cached_receipts_recovered=true deadline_rebound=true global_cleanup_pending=true"
    );
}

#[test]
fn confirmed_retention_operation_commits_with_policy_and_keeps_exact_related_copies() {
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = database(dir.path());
    let now = Arc::new(AtomicI64::new(100 * DAY_MS));
    let store = retention(&db, now.clone());
    let source = source_ref();
    let dependent = source_ref();
    let unrelated = source_ref();
    store
        .register(
            registration(
                "work:old",
                RetentionClass::WorkRecord,
                DAY_MS,
                vec![source.clone()],
            ),
            epochs(),
        )
        .unwrap();
    let mut inv = inventory(vec![source, dependent.clone(), unrelated.clone()]);
    let related_copy = RunId::new();
    let unrelated_copy = RunId::new();
    inv.copies.extend([
        CopyRecord {
            id: related_copy,
            kind: CopyKind::IndependentExport,
            sources: vec![dependent.clone()],
        },
        CopyRecord {
            id: unrelated_copy,
            kind: CopyKind::IndependentExport,
            sources: vec![unrelated],
        },
    ]);
    let operation = RunId::new();
    let device = RetentionDevice { device: DeviceId::new(), trust_generation: 3 };
    let choice = store.preview_shorten_with_devices(operation, 30, &inv, vec![device.clone()]).unwrap();
    assert_eq!(choice.phone_devices(), Some(std::slice::from_ref(&device)));
    assert_eq!(store.readable_policy_revision().unwrap(), 1);
    assert!(store.retention_operation(operation).unwrap().is_none());
    let before = db.memory_seq().unwrap();
    let calls = std::cell::Cell::new(0);
    assert!(
        store
            .apply_shorten_with_related_sources(
                &choice,
                &inv,
                std::slice::from_ref(&dependent),
                &|| {
                    calls.set(calls.get() + 1);
                    calls.get() < 3
                }
            )
            .is_err()
    );
    assert_eq!(calls.get(), 3);
    assert_eq!(db.memory_seq().unwrap(), before);
    assert!(store.retention_operation(operation).unwrap().is_none());
    assert!(store.recent_retention_operations(10).unwrap().is_empty());
    assert_eq!(store.policy().unwrap().work_days, 180);
    assert_eq!(store.policy().unwrap().revision, 1);
    assert!(matches!(store.readable_policy_revision(), Err(LifecycleError::Stale)));
    store
        .apply_shorten_with_related_sources(&choice, &inv, &[dependent], &|| true)
        .unwrap();
    assert_eq!(store.readable_policy_revision().unwrap(), 2);
    drop(store);
    drop(db);
    let (db, _) = database(dir.path());
    let cold = retention(&db, now);
    assert_eq!(cold.policy().unwrap().work_days, 30);
    assert_eq!(cold.readable_policy_revision().unwrap(), 2);
    let status = cold.retention_operation(operation).unwrap().unwrap();
    assert_eq!((status.operation, status.work_days), (operation, 30));
    assert_eq!(status.policy_revision, 2);
    assert_eq!(status.phone_devices, Some(vec![device]));
    assert!(!status.pending_text && status.pending_other_records);
    assert_eq!(
        status
            .copies
            .iter()
            .filter(|c| c.disposition == CopyDisposition::OutsideManagedBoundary)
            .map(|c| c.copy_id)
            .collect::<Vec<_>>(),
        [related_copy]
    );
    assert!(
        status
            .copies
            .iter()
            .any(|c| c.disposition == CopyDisposition::PendingDeviceAcknowledgement)
    );
    assert!(
        status
            .copies
            .iter()
            .any(|c| c.disposition == CopyDisposition::PendingBackupRewriteOrInvalidation)
    );
    cold.acknowledge_cleaned("work:old", epochs(), &|| true)
        .unwrap();
    assert!(
        !cold
            .retention_operation(operation)
            .unwrap()
            .unwrap()
            .pending_other_records
    );
}

#[test]
fn real_source_reads_expire_before_sweep_and_preserve_independent_text_or_original() {
    let dir = tempfile::tempdir().unwrap();
    let (db, key) = database(dir.path());
    let now = Arc::new(AtomicI64::new(fixture::at(1).utc.timestamp_millis()));
    let ret = retention(&db, now.clone());
    let text = ret.clone();
    let clock = now.clone();
    let source = SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    )
    .with_text_retention_gate(Arc::new(move |r| {
        text.allows(&format!("text:{}", r.source.idempotency_key()))
    }))
    .with_binary_retention(Arc::new(move || clock.load(Ordering::SeqCst)))
    .unwrap();
    // Real encrypted raw bytes and representation, independently registered.
    // Fixture is an authored user statement, not an acoustic-quality sample.
    let anchor = now.load(Ordering::SeqCst);
    let register_text = |r: &SourceRecord| {
        ret.register(
            registration(
                &format!("text:{}", r.source.idempotency_key()),
                RetentionClass::WorkText,
                anchor,
                vec![r.source.clone()],
            ),
            epochs(),
        )
        .unwrap();
    };
    let e = fixture::source_with_record_hook(
        &source,
        "原音过期后仍可使用的受控文字",
        1,
        UseScope::LongTerm,
        register_text,
    );
    let fixed = fixture::source_with_record_hook(
        &source,
        "独立固定原件，文本期限另算",
        2,
        UseScope::LongTerm,
        register_text,
    );
    let mut fixed_reg = registration(
        "fixed:two",
        RetentionClass::FixedOriginal,
        anchor,
        vec![fixed.source.clone()],
    );
    assert!(ret.register(fixed_reg.clone(), epochs()).is_err());
    fixed_reg.explicit_until_ms = Some(anchor + 365 * DAY_MS);
    let fixed_raw = ret.register(fixed_reg, epochs()).unwrap();
    source
        .schedule_binary_expiry(
            &fixed.source,
            &fixed.source_revision,
            fixed_raw.deadline_ms,
            |_| true,
        )
        .unwrap();
    ret.register(
        registration(
            &format!("text:{}", e.source.idempotency_key()),
            RetentionClass::WorkText,
            anchor,
            vec![e.source.clone()],
        ),
        epochs(),
    )
    .unwrap();
    let raw = ret
        .register(
            registration(
                "audio:one",
                RetentionClass::OriginalAudio,
                anchor,
                vec![e.source.clone()],
            ),
            epochs(),
        )
        .unwrap();
    source
        .schedule_binary_expiry(&e.source, &e.source_revision, raw.deadline_ms, |_| true)
        .unwrap();
    now.store(anchor + 7 * DAY_MS - 1, Ordering::SeqCst);
    assert!(source.raw_bytes(&e.source, &UseScope::LongTerm).is_ok());
    now.fetch_add(1, Ordering::SeqCst);
    assert!(matches!(
        source.raw_bytes(&e.source, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Expired))
    ));
    assert!(
        source
            .resolve(&e, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .is_some()
    );
    assert_eq!(ret.due(100).unwrap().len(), 1);
    assert!(
        std::fs::read_dir(dir.path().join("blobs"))
            .unwrap()
            .next()
            .is_some()
    );
    assert_eq!(
        source
            .sweep_binary_expiry(now.load(Ordering::SeqCst))
            .unwrap(),
        1
    );
    assert!(source.resolve(&e, &UseScope::LongTerm).is_ok());
    now.store(anchor + 180 * DAY_MS, Ordering::SeqCst);
    assert!(matches!(
        source.resolve(&e, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Expired))
    ));
    assert!(
        source
            .view(&e.source, &UseScope::LongTerm)
            .unwrap()
            .units
            .is_empty()
    );
    let mut view = RepresentationView {
        source: e.source.clone(),
        revision: e.source_revision.clone(),
        units: vec![ParsedUnit {
            unit: DocumentUnit::UserStatement,
            text: "旧作业不得恢复过期正文".into(),
            audio_range: None,
        }],
        gaps: vec![],
        audio_layout: None,
        image_layout: None,
        extensions: vec![],
    };
    assert!(
        source
            .publish_representation(&e.source, &e.source_revision, view.clone(), false)
            .is_err()
    );
    // An explicitly fixed independent original can outlive text. Text TTL must
    // not be implemented by denying the entire source or its authorized bytes.
    now.store(anchor + 181 * DAY_MS, Ordering::SeqCst);
    assert!(source.resolve(&fixed, &UseScope::LongTerm).is_err());
    assert!(source.raw_bytes(&fixed.source, &UseScope::LongTerm).is_ok());
    view.units.clear();
    println!(
        "RETENTION actual_sqlcipher=true raw_7d_text_180d=true scan_not_required=true fixed_raw_independent=true"
    );
}

#[test]
fn expired_text_cleanup_removes_stored_revisions_but_retains_separately_authorized_raw() {
    let dir = tempfile::tempdir().unwrap();
    let (db, key) = database(dir.path());
    let start = fixture::at(1).utc.timestamp_millis();
    let now = Arc::new(AtomicI64::new(start));
    let catalog = retention(&db, now.clone());
    let read_retention = catalog.clone();
    let store = SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    )
    .with_text_retention_gate(Arc::new(move |record| {
        read_retention.allows(&format!("text:{}", record.source.idempotency_key()))
    }));
    let first = fixture::source_with_record_hook(
        &store,
        "old parsed text must be removed",
        1,
        UseScope::LongTerm,
        |record| {
            catalog
                .register(
                    registration(
                        &format!("text:{}", record.source.idempotency_key()),
                        RetentionClass::WorkText,
                        start,
                        vec![record.source.clone()],
                    ),
                    epochs(),
                )
                .unwrap();
        },
    );
    let raw = store.raw_bytes(&first.source, &UseScope::LongTerm).unwrap();
    let mut next = store.view(&first.source, &UseScope::LongTerm).unwrap();
    next.units[0].text = "current parsed text must also be removed".into();
    next.extensions.push(RepresentationExtension {
        namespace: "test".into(),
        schema_version: 1,
        artifact: TextArtifact::Excerpt,
        payload: serde_json::json!({"tag":"derived expiration witness"}),
        dependencies: vec![],
    });
    store
        .publish_representation(&first.source, &first.source_revision, next, false)
        .unwrap();
    let deadline = start + 180 * DAY_MS;
    assert!(
        store
            .expire_text_if_due(&first.source, deadline, epochs(), |_, _| true)
            .is_err(),
        "a trusted caller cannot purge readable text early"
    );
    now.store(deadline, Ordering::SeqCst);
    let due = catalog.due(10).unwrap().remove(0);
    assert_eq!(due.deadline_ms, deadline);
    assert!(matches!(
        store.resolve(&first, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Expired))
    ));
    assert!(
        store
            .expire_text_if_due(&first.source, deadline, epochs(), |_, _| false)
            .is_err()
    );
    let check = |source: &SourceRef, timestamp: i64| {
        due.registration.sources.as_slice() == std::slice::from_ref(source)
            && timestamp == due.deadline_ms
            && catalog.is_due(&due)
    };
    let receipt = store
        .expire_text_if_due(&first.source, deadline, epochs(), check)
        .unwrap();
    assert_eq!(receipt.revisions_cleaned, 3);
    let revision_bodies: Vec<String> = db
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT view_json FROM ing_revisions ORDER BY number",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(revision_bodies.len(), 3);
    for body in revision_bodies {
        let view: RepresentationView = serde_json::from_str(&body).unwrap();
        assert!(view.units.is_empty() && view.extensions.is_empty());
        assert_eq!(view.gaps[0].reason, UnavailableReason::Expired);
        assert!(!body.contains("expiration witness") && !body.contains("parsed text"));
    }
    assert_eq!(
        store
            .raw_bytes(&first.source, &UseScope::LongTerm)
            .unwrap()
            .as_slice(),
        raw.as_slice()
    );
    let seq = db.memory_seq().unwrap();
    assert_eq!(
        store
            .expire_text_if_due(&first.source, deadline, epochs(), check)
            .unwrap()
            .revisions_cleaned,
        receipt.revisions_cleaned
    );
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert!(
        catalog.is_due(&due),
        "ING reply alone does not complete all derived owners"
    );
}

#[test]
fn ordinary_frame_never_exceeds_five_minutes_and_keyframe_needs_separate_finite_permission() {
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = database(dir.path());
    let now = Arc::new(AtomicI64::new(1000));
    let ret = retention(&db, now.clone());
    let s = source_ref();
    let ordinary = ret
        .register(
            registration(
                "frame:ordinary",
                RetentionClass::OrdinaryFrame,
                1000,
                vec![s.clone()],
            ),
            epochs(),
        )
        .unwrap();
    assert_eq!(ordinary.deadline_ms, 301000);
    let mut key = registration(
        "frame:key",
        RetentionClass::AuthorizedKeyframe,
        1000,
        vec![s],
    );
    assert!(ret.register(key.clone(), epochs()).is_err());
    key.explicit_until_ms = Some(1000 + 180 * DAY_MS);
    ret.register(key.clone(), epochs()).unwrap();
    now.store(301000, Ordering::SeqCst);
    assert!(!ret.allows("frame:ordinary"));
    assert!(ret.allows("frame:key"));
    key.explicit_until_ms = Some(1000 + 365 * DAY_MS);
    assert!(ret.register(key, epochs()).is_err());
    now.store(1000 + 180 * DAY_MS, Ordering::SeqCst);
    assert!(!ret.allows("frame:key"));
    now.store(1000, Ordering::SeqCst);
    assert!(
        !ret.allows("frame:key"),
        "wall-clock rollback cannot revive observed expiration"
    );
}

#[test]
fn policy_shortening_previews_exact_records_shared_sources_and_remote_pending_then_survives_reopen()
{
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = database(dir.path());
    let now = Arc::new(AtomicI64::new(100 * DAY_MS));
    let ret = retention(&db, now.clone());
    let exclusive = source_ref();
    let shared = source_ref();
    let kept = source_ref();
    let all = vec![exclusive.clone(), shared.clone(), kept.clone()];
    let mut old = registration(
        "record:exclusive",
        RetentionClass::WorkRecord,
        10 * DAY_MS,
        vec![exclusive.clone()],
    );
    old.derived_keys = vec!["RET:index:exclusive".into()];
    ret.register(old, epochs()).unwrap();
    ret.register(
        registration(
            "record:shared-old",
            RetentionClass::WorkRecord,
            10 * DAY_MS,
            vec![shared.clone()],
        ),
        epochs(),
    )
    .unwrap();
    ret.register(
        registration(
            "record:shared-new",
            RetentionClass::WorkRecord,
            90 * DAY_MS,
            vec![shared.clone(), kept],
        ),
        epochs(),
    )
    .unwrap();
    let inv = inventory(all);
    let prepared = ret.preview_shorten(RunId::new(), 30, &inv).unwrap();
    assert_eq!(prepared.preview().impact.entries.len(), 2);
    assert_eq!(prepared.preview().impact.exclusive_sources, vec![exclusive]);
    assert_eq!(prepared.preview().impact.shared_sources, vec![shared]);
    assert_eq!(
        prepared.preview().impact.derived_keys,
        vec!["RET:index:exclusive"]
    );
    assert_eq!(prepared.preview().impact.copies.len(), 2);
    assert!(ret.allows("record:exclusive"));
    assert_eq!(ret.policy().unwrap().work_days, 180);
    assert!(ret.apply_shorten(&prepared, &inv, &|| false).is_err());
    assert!(ret.allows("record:exclusive"));
    let mut changed = inv.clone();
    changed.revision += 1;
    assert!(ret.apply_shorten(&prepared, &changed, &|| true).is_err());
    let applied = ret.apply_shorten(&prepared, &inv, &|| true).unwrap();
    assert_eq!(applied.entries.len(), 2);
    assert!(!ret.allows("record:exclusive"));
    assert!(ret.allows("record:shared-new"));
    assert_eq!(ret.policy().unwrap().revision, 2);
    assert!(
        applied
            .copies
            .iter()
            .any(|c| c.disposition == CopyDisposition::PendingDeviceAcknowledgement)
    );
    assert!(
        ret.acknowledge_cleaned("record:exclusive", epochs(), &|| false)
            .is_err()
    );
    drop(ret);
    drop(db);
    let (db, _) = database(dir.path());
    let ret = retention(&db, now);
    assert!(!ret.allows("record:exclusive"));
    assert_eq!(ret.policy().unwrap().work_days, 30);
    assert_eq!(ret.due(100).unwrap().len(), 2);
    assert!(ret.apply_shorten(&prepared, &inv, &|| true).is_err());
    println!(
        "RETENTION_PREVIEW records=2 exclusive=1 shared=1 remote_pending=true reopen_expired=true"
    );
}

struct ActualTemporaryPort {
    owner: &'static str,
    source: Option<Arc<SourceStore>>,
    memory: Option<Arc<MemoryRepository>>,
    ready: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<RunId>>>,
}
impl TemporaryParticipant for ActualTemporaryPort {
    fn module_id(&self) -> &'static str {
        self.owner
    }
    fn end_run(&self, run: RunId) -> Result<bool, LifecycleError> {
        self.seen.lock().unwrap().push(run);
        if !self.ready.load(Ordering::SeqCst) {
            return Ok(false);
        }
        if let Some(source) = &self.source {
            source
                .end_run(run)
                .map_err(|_| LifecycleError::Persistence)?;
        }
        if let Some(memory) = &self.memory {
            memory
                .end_run(run)
                .map_err(|_| LifecycleError::Persistence)?;
        }
        Ok(true)
    }
}

#[test]
fn temporary_end_denies_before_cleanup_and_new_boot_never_reauthorizes_old_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (db, key) = database(dir.path());
    let now = Arc::new(AtomicI64::new(fixture::at(1).utc.timestamp_millis()));
    let slot: Arc<Mutex<Option<Arc<TemporaryScopeRegistry>>>> = Arc::new(Mutex::new(None));
    let check = slot.clone();
    let source = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
        Arc::new(move |r, _| match r.use_scope {
            UseScope::LongTerm => true,
            UseScope::RunOnly { run_id } => check
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|r| r.allows(run_id)),
        }),
    ));
    let memory = Arc::new(
        MemoryRepository::new(
            db.module_writer("MEM").unwrap(),
            db.read_view(),
            source.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let ready = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(vec![]));
    let ports: Vec<Arc<dyn TemporaryParticipant>> = vec![
        Arc::new(ActualTemporaryPort {
            owner: "ING",
            source: Some(source.clone()),
            memory: None,
            ready: ready.clone(),
            seen: seen.clone(),
        }),
        Arc::new(ActualTemporaryPort {
            owner: "MEM",
            source: None,
            memory: Some(memory.clone()),
            ready: ready.clone(),
            seen,
        }),
    ];
    let clock = now.clone();
    let temp = Arc::new(
        TemporaryScopeRegistry::new(
            db.module_writer("LIF").unwrap(),
            db.read_view(),
            BootId::new(),
            epochs(),
            Arc::new(move || clock.load(Ordering::SeqCst)),
            ports,
        )
        .unwrap(),
    );
    *slot.lock().unwrap() = Some(temp.clone());
    let run = temp
        .open(vec!["ING".into(), "MEM".into()], &|| true)
        .unwrap();
    let e = fixture::source(
        &source,
        "仅本次任务的私密受控金丝雀",
        1,
        UseScope::RunOnly { run_id: run },
    );
    let p = fixture::proposal(
        e.clone(),
        "仅本次任务的私密受控金丝雀",
        "仅本次任务的私密受控金丝雀",
        1,
        UseScope::RunOnly { run_id: run },
    );
    let fact = memory.confirm_user(p.clone(), fixture::at(1)).unwrap();
    let before = db.memory_seq().unwrap();
    let first = temp.close(run).unwrap();
    assert!(first.closed && !first.complete);
    assert!(!temp.allows(run));
    assert!(
        source
            .resolve(&e, &UseScope::RunOnly { run_id: run })
            .is_err()
    );
    assert!(memory.confirm_user(p, fixture::at(1)).is_err());
    assert!(
        memory
            .read_fact(&fact.revision, &UseScope::RunOnly { run_id: run }, false)
            .is_err()
    );
    ready.store(true, Ordering::SeqCst);
    assert!(temp.close(run).unwrap().complete);
    assert!(!temp.allows(run));
    assert!(
        db.memory_seq().unwrap() > before,
        "technical cleanup metadata, not R1 bodies, is journaled"
    );
    let rows = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM mem_claim_revisions", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(rows, 0);
    let orphan = temp
        .open(vec!["ING".into(), "MEM".into()], &|| true)
        .unwrap();
    assert!(temp.allows(orphan));
    let clock = now.clone();
    let reboot = TemporaryScopeRegistry::new(
        db.module_writer("LIF").unwrap(),
        db.read_view(),
        BootId::new(),
        epochs(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
        vec![],
    )
    .unwrap();
    assert!(!reboot.allows(orphan));
    assert_eq!(reboot.pending_cleanup().unwrap(), vec![orphan]);
    let receipt = reboot.recover().unwrap();
    assert!(!receipt[0].complete);
    assert_eq!(receipt[0].pending_modules.len(), 2);
    now.fetch_add(DAY_MS, Ordering::SeqCst);
    assert!(!temp.allows(orphan));
    assert_eq!(temp.pending_cleanup().unwrap(), vec![orphan]);
    assert!(temp.close(orphan).unwrap().complete);
    println!(
        "R1 actual_ing_mem_cleanup=true old_run_replay_denied=true new_boot_fail_closed=true max_age_24h=true"
    );
}

#[test]
fn ten_thousand_actual_encrypted_catalog_records_have_bounded_hot_reads_and_measured_policy_preview()
 {
    use std::time::Instant;
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = database(dir.path());
    let now = Arc::new(AtomicI64::new(200 * DAY_MS));
    let ret = retention(&db, now.clone());
    let source = source_ref();
    let inv = inventory(vec![source.clone()]);
    let started = Instant::now();
    for batch in 0..10 {
        let entries = (batch * 1000..(batch + 1) * 1000)
            .map(|n| {
                registration(
                    &format!("record:perf:{n:05}"),
                    RetentionClass::WorkRecord,
                    (21 + n % 180) as i64 * DAY_MS,
                    vec![source.clone()],
                )
            })
            .collect();
        assert_eq!(ret.register_batch(entries, epochs()).unwrap().len(), 1000);
    }
    let adoption_ms = started.elapsed().as_secs_f64() * 1000.;
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM lif_retention_entries", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        10000
    );
    let write = ret.clone();
    let other = source.clone();
    let writer = std::thread::spawn(move || {
        for n in 0..100 {
            write
                .register(
                    registration(
                        &format!("record:concurrent:{n}"),
                        RetentionClass::WorkRecord,
                        200 * DAY_MS,
                        vec![other.clone()],
                    ),
                    epochs(),
                )
                .unwrap();
        }
    });
    let mut micros = vec![];
    for n in 0..10000 {
        let key = format!("record:perf:{:05}", (n * 7919) % 10000);
        let start = Instant::now();
        assert!(ret.allows(&key));
        micros.push(start.elapsed().as_secs_f64() * 1_000_000.);
    }
    writer.join().unwrap();
    micros.sort_by(f64::total_cmp);
    let p95_us = micros[9499];
    assert!(
        p95_us < 5000.,
        "pure hot gate p95 should remain under 5ms in this debug environment: {p95_us}"
    );
    let start = Instant::now();
    let p = ret.preview_shorten(RunId::new(), 30, &inv).unwrap();
    let preview_ms = start.elapsed().as_secs_f64() * 1000.;
    assert!(p.preview().impact.entries.len() > 8000);
    assert!(preview_ms < 5000.);
    let start = Instant::now();
    let impact = ret.apply_shorten(&p, &inv, &|| true).unwrap();
    let apply_ms = start.elapsed().as_secs_f64() * 1000.;
    assert!(impact.entries.len() > 8000);
    drop(ret);
    let start = Instant::now();
    let reopened = retention(&db, now);
    let reopen_ms = start.elapsed().as_secs_f64() * 1000.;
    assert!(!reopened.allows("record:perf:00000"));
    assert!(reopened.allows("record:concurrent:0"));
    let mut history_reads_ms = Vec::new();
    for _ in 0..30 {
        let started = Instant::now();
        let status = reopened
            .retention_operation(p.preview().operation)
            .unwrap()
            .unwrap();
        assert!(status.pending_other_records);
        history_reads_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    history_reads_ms.sort_by(f64::total_cmp);
    let history_p95_ms = history_reads_ms[28];
    assert!(history_p95_ms < 1000.0);
    println!(
        "RETENTION_PERF {}",
        serde_json::json!({"actual_sqlcipher_records":10100,"distinct_business_documents":0,"controlled_metadata":true,"adoption_10000_ms":adoption_ms,"hot_reads":10000,"concurrent_writes":100,"read_p95_us":p95_us,"read_max_us":micros[9999],"preview_ms":preview_ms,"apply_ms":apply_ms,"reopen_ms":reopen_ms,"expired":impact.entries.len(),"history_reads":30,"history_read_p95_ms":history_p95_ms,"build":"debug"})
    );

    let text_entries = (1..=1024)
        .map(|sequence| {
            let source = SourceRef {
                sequence,
                ..source.clone()
            };
            RetentionRegistration {
                key: source_text_key(&source),
                owner: "ING".into(),
                class: RetentionClass::WorkText,
                anchor_ms: 120 * DAY_MS,
                explicit_until_ms: None,
                sources: vec![source],
                derived_keys: vec![],
            }
        })
        .collect::<Vec<_>>();
    let mut text = Vec::new();
    for chunk in text_entries.chunks(512) {
        text.extend(reopened.register_batch(chunk.to_vec(), epochs()).unwrap());
    }
    for chunk in text[..976].chunks(256) {
        for owner in TextCleanupOwner::STEPS
            .into_iter()
            .filter(|owner| *owner != TextCleanupOwner::Tasks)
        {
            reopened
                .record_text_cleanup(owner, chunk, epochs(), &|| true)
                .unwrap();
        }
    }
    let source_and_index = [
        TextCleanupOwner::Ingestion,
        TextCleanupOwner::IngestionDependencies,
        TextCleanupOwner::Retrieval,
        TextCleanupOwner::RetrievalDependencies,
    ];
    let mut ms = Vec::new();
    for _ in 0..30 {
        let start = Instant::now();
        let first = reopened
            .pending_text_cleanup_page_for(None, 32, &source_and_index)
            .unwrap();
        assert_eq!(first.len(), 32);
        let rest = reopened
            .pending_text_cleanup_page_for(
                Some(&first.last().unwrap().registration.key),
                32,
                &source_and_index,
            )
            .unwrap();
        assert_eq!(rest.len(), 16);
        ms.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    ms.sort_by(f64::total_cmp);
    println!(
        "LIF_TEXT_QUEUE_PERF catalog_records=11124 simulated_paused_reassessment=976 pending_source_and_index=48 pages=2 samples=30 p50_ms={:.3} p95_ms={:.3}",
        ms[14], ms[28]
    );
}

#[test]
fn stale_second_catalog_cannot_apply_a_preview_over_newly_registered_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = database(dir.path());
    let now = Arc::new(AtomicI64::new(100 * DAY_MS));
    let first = retention(&db, now.clone());
    let source = source_ref();
    first
        .register(
            registration(
                "record:old",
                RetentionClass::WorkRecord,
                DAY_MS,
                vec![source.clone()],
            ),
            epochs(),
        )
        .unwrap();
    let stale = retention(&db, now);
    let inv = inventory(vec![source.clone()]);
    let preview = stale.preview_shorten(RunId::new(), 30, &inv).unwrap();
    first
        .register(
            registration(
                "record:later",
                RetentionClass::WorkRecord,
                90 * DAY_MS,
                vec![source],
            ),
            epochs(),
        )
        .unwrap();
    assert!(matches!(
        stale.apply_shorten(&preview, &inv, &|| true),
        Err(LifecycleError::Stale)
    ));
    assert_eq!(first.policy().unwrap().work_days, 180);
}
