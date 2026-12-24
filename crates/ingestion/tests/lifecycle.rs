//! Real encrypted bytes, parsed revisions and exact representation ancestry.
#[path = "cases/reassessment.rs"]
mod reassessment_cases;
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::{BlobReceipt, BlobStore, MigrationRegistry, ProfileKey, Storage};
use sha2::{Digest, Sha256};
use std::sync::Arc;
fn at() -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-11-14T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
fn setup(path: &std::path::Path) -> (Storage, SourceStore) {
    let mut registry = MigrationRegistry::default();
    for m in [
        migration(),
        binary_retention_migration(),
        canonical_links::canonical_links_migration(),
        lifecycle_migration(),
        reassessment_migration(),
    ] {
        registry.register(m).unwrap();
    }
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([101; 16]), [102; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let store = SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    );
    (db, store)
}
fn source(store: &SourceStore, text: &str) -> EvidenceRef {
    let no = Availability::Unavailable {
        reason: UnavailableReason::NotCollected,
    };
    let t = at();
    let raw = store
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
                resource: Resource {
                    channel: Channel::File,
                    id: format!("fixture:{text}"),
                },
                display_name: text.into(),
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
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            },
            text.as_bytes(),
        )
        .unwrap();
    publish(store, &raw, text, vec![])
}
fn publish(
    store: &SourceStore,
    old: &SourceRecord,
    text: &str,
    parents: Vec<EvidenceRef>,
) -> EvidenceRef {
    let parsed = store
        .publish_representation(
            &old.source,
            &old.revision,
            RepresentationView {
                source: old.source.clone(),
                revision: old.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
                    text: text.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: if parents.is_empty() {
                    vec![]
                } else {
                    vec![RepresentationExtension {
                        namespace: "lifecycle_test".into(),
                        schema_version: 1,
                        artifact: TextArtifact::Excerpt,
                        payload: serde_json::json!({"corrected_text":text}),
                        dependencies: parents,
                    }]
                },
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
fn command(target: &EvidenceRef, binary: bool) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![target.source.clone()],
            purpose: "explicit-test-deletion".into(),
        },
        targets: vec![target.source.clone()],
        artifacts: if binary {
            LifecycleArtifacts::BinaryOnly
        } else {
            LifecycleArtifacts::AllArtifacts
        },
    }
}
#[test]
fn delete_parent_clears_only_its_dependent_revisions_and_keeps_later_independent_correction() {
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let a = source(&store, "PRIVATE_A_CORRECTION_7421");
    let b = source(&store, "independent original B");
    let c = source(&store, "independent correction C");
    let old = store.current(&b.source, &UseScope::LongTerm).unwrap();
    let affected = publish(&store, &old, "PRIVATE_A_CORRECTION_7421", vec![a.clone()]);
    let old = store.current(&b.source, &UseScope::LongTerm).unwrap();
    let fresh = publish(&store, &old, "independent correction C", vec![c.clone()]);
    let dependencies = store
        .lifecycle_affected(std::slice::from_ref(&a.source))
        .unwrap();
    assert!(dependencies.includes(&a) && dependencies.includes(&affected));
    assert!(!dependencies.includes(&fresh) && !dependencies.includes(&c));
    let req = command(&a, false);
    assert!(store.apply(&req).unwrap().complete);
    assert!(store.resolve(&a, &UseScope::LongTerm).is_err());
    assert!(store.resolve(&affected, &UseScope::LongTerm).is_err());
    assert_eq!(
        store
            .resolve(&fresh, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("independent correction C")
    );
    assert_eq!(
        store.raw_bytes(&b.source, &UseScope::LongTerm).unwrap(),
        b"independent original B"
    );
    let count=db.read_view().query(|c|c.query_row("SELECT (SELECT count(*) FROM ing_revisions WHERE view_json LIKE '%PRIVATE_A_CORRECTION_7421%' OR record_json LIKE '%PRIVATE_A_CORRECTION_7421%')+(SELECT count(*) FROM ing_sources WHERE current_json LIKE '%PRIVATE_A_CORRECTION_7421%')",[],|r|r.get::<_,i64>(0))).unwrap();
    assert_eq!(count, 0);
    let before = db.memory_seq().unwrap();
    store.apply(&req).unwrap();
    assert_eq!(db.memory_seq().unwrap(), before);
    println!(
        "ING_PHYSICAL deleted_marker_sql_rows=0 dependent_old_revision_removed=true independent_new_revision_retained=true"
    );
}

#[test]
fn text_expiry_clears_direct_and_transitive_artifacts_without_erasing_independent_originals() {
    use std::sync::atomic::{AtomicI64, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let scope = UseScope::LongTerm;
    let deadline = (at().utc + chrono::Duration::days(30)).timestamp_millis();
    let expired = source(&store, "fixed parent original");
    let parent_key = expired.source.clone();
    let clock = Arc::new(AtomicI64::new(deadline - 1));
    let now = clock.clone();
    let store = store.with_text_retention_gate(Arc::new(move |r| {
        r.source != parent_key || now.load(Ordering::SeqCst) < deadline
    }));
    let current = |e: &EvidenceRef| store.current(&e.source, &scope).unwrap();
    let target = source(&store, "independent mixed original");
    let old = current(&target);
    let transcript = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let mixed = store
        .publish_representation(
            &old.source,
            &old.revision,
            RepresentationView {
                source: old.source.clone(),
                revision: old.revision.clone(),
                units: vec![
                    ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: "RETIRED_EXCERPT_084731".into(),
                        audio_range: None,
                    },
                    ParsedUnit {
                        unit: transcript.clone(),
                        text: "independent speech".into(),
                        audio_range: None,
                    },
                ],
                gaps: vec![],
                audio_layout: Some(AudioLayout {
                    samples_per_channel: 16_000,
                    sample_rate: 16_000,
                    channels: 1,
                }),
                image_layout: None,
                extensions: vec![RepresentationExtension {
                    namespace: "retention_test".into(),
                    schema_version: 1,
                    artifact: TextArtifact::Excerpt,
                    payload: serde_json::json!({"copy":"RETIRED_EXCERPT_084731"}),
                    dependencies: vec![expired.clone()],
                }],
            },
            false,
        )
        .unwrap();
    let text_ref = |unit| EvidenceRef {
        source: mixed.source.clone(),
        source_revision: mixed.revision.clone(),
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: 11,
        },
    };
    let affected = text_ref(DocumentUnit::Text);
    let independent = text_ref(transcript.clone());
    let raw_anchor = EvidenceRef {
        source: mixed.source.clone(),
        source_revision: mixed.revision.clone(),
        locator: EvidenceLocator::Audio {
            start_sample: 0,
            end_sample: 16_000,
            sample_rate: 16_000,
            channel: 0,
        },
    };
    let prior = source(&store, "original of amended result");
    let historical = publish(
        &store,
        &current(&prior),
        "RETIRED_HISTORY_084731",
        vec![affected.clone()],
    );
    let chain = source(&store, "original of current result");
    let downstream = publish(
        &store,
        &current(&chain),
        "RETIRED_NEW_084731",
        vec![affected.clone()],
    );
    let safe = source(&store, "original of independently supported result");
    let unaffected = publish(
        &store,
        &current(&safe),
        "retained by audio and transcript",
        vec![raw_anchor.clone(), independent.clone()],
    );
    let replacement = publish(
        &store,
        &current(&prior),
        "new independent correction",
        vec![unaffected.clone()],
    );
    let impact = store
        .with_dependent_text_scope(std::slice::from_ref(&expired.source), |impact| impact)
        .unwrap();
    assert_eq!(impact.len(), 3);
    assert!(
        impact
            .iter()
            .all(|entry| entry.excerpt && !entry.transcript)
    );
    assert!(
        impact
            .iter()
            .any(|entry| entry.revision == historical.source_revision)
    );
    assert!(store.resolve(&downstream, &scope).is_ok());
    let pinned = store
        .read_snapshot(&downstream.source, &downstream.source_revision, &scope)
        .unwrap();
    let due = |s: &SourceRef, when| {
        *s == expired.source && when == deadline && clock.load(Ordering::SeqCst) >= when
    };
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    assert!(
        store
            .expire_dependent_text_if_due(&expired.source, deadline, epochs.clone(), due)
            .is_err()
    );
    clock.store(deadline, Ordering::SeqCst);
    assert!(matches!(
        store.resolve(&downstream, &scope),
        Err(IngestionError::Unavailable(UnavailableReason::Expired))
    ));
    store
        .expire_text_if_due(&expired.source, deadline, epochs.clone(), due)
        .unwrap();
    let calls = std::cell::Cell::new(0);
    let seq = db.memory_seq().unwrap();
    assert!(
        store
            .expire_dependent_text_if_due(&expired.source, deadline, epochs.clone(), |_, _| {
                calls.set(calls.get() + 1);
                calls.get() < 4
            })
            .is_err()
    );
    assert_eq!(calls.get(), 4);
    assert_eq!(db.memory_seq().unwrap(), seq);
    let started = std::time::Instant::now();
    let result = store
        .expire_dependent_text_if_due(&expired.source, deadline, epochs.clone(), due)
        .unwrap();
    let cleanup_ms = started.elapsed().as_secs_f64() * 1_000.;
    assert_eq!(result.affected, impact);
    assert!(store.resolve(&downstream, &scope).is_err());
    drop(pinned);
    let mixed_available = current(&affected).availability;
    assert_eq!(
        mixed_available.excerpt,
        Availability::Unavailable {
            reason: UnavailableReason::Expired
        }
    );
    assert_eq!(mixed_available.transcript, Availability::Available);
    assert_eq!(mixed_available.raw, Availability::Available);
    let with_only_speech = store.view(&mixed.source, &scope).unwrap();
    assert_eq!(with_only_speech.units.len(), 1);
    assert_eq!(with_only_speech.units[0].unit, transcript);
    assert!(store.resolve(&unaffected, &scope).is_ok());
    assert!(store.resolve(&replacement, &scope).is_ok());
    assert!(store.resolve(&historical, &scope).is_err());
    assert_eq!(
        store.display_raw_bytes(&expired.source, &scope).unwrap(),
        b"fixed parent original"
    );
    assert_eq!(
        store.display_raw_bytes(&mixed.source, &scope).unwrap(),
        b"independent mixed original"
    );
    let rows: i64 = db
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT count(*) FROM ing_revisions WHERE view_json LIKE '%RETIRED_%084731%'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(rows, 0);
    let seq = db.memory_seq().unwrap();
    let repeat = store
        .expire_dependent_text_if_due(&expired.source, deadline, epochs.clone(), due)
        .unwrap();
    assert_eq!(repeat.affected, result.affected);
    assert_eq!(db.memory_seq().unwrap(), seq);
    drop(store);
    drop(db);
    let (cold_db, cold) = setup(dir.path());
    let expired_source = expired.source.clone();
    let cold =
        cold.with_text_retention_gate(Arc::new(move |record| record.source != expired_source));
    assert!(cold.resolve(&downstream, &scope).is_err());
    assert!(cold.resolve(&unaffected, &scope).is_ok());
    assert!(cold.resolve(&replacement, &scope).is_ok());
    let seq = cold_db.memory_seq().unwrap();
    let cold_receipt = cold
        .expire_dependent_text_if_due(&expired.source, deadline, epochs, due)
        .unwrap();
    assert_eq!(cold_receipt.affected, result.affected);
    assert_eq!(cold_db.memory_seq().unwrap(), seq);
    println!(
        "ING_TEXT_DEPENDENCIES cleaned_revisions=3 retained_raw=true retained_transcript=true retained_latest_independent=true blocked_before_sweep=true stale_commit_rolled_back=true cold_verified=true replay_writes=0 cleanup_ms={cleanup_ms:.3}"
    );
}

#[test]
fn binary_only_purge_removes_real_encrypted_blob_and_keeps_all_text_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let r = source(&store, "retained authorized text");
    let raw = db
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT blob_json FROM ing_sources WHERE source_key=?1",
                [r.source.idempotency_key()],
                |row| row.get::<_, String>(0),
            )
        })
        .unwrap();
    let blob: BlobReceipt = serde_json::from_str(&raw).unwrap();
    let path = dir.path().join("blobs").join(&blob.relative_path);
    assert!(path.exists());
    let receipt = store.apply(&command(&r, true)).unwrap();
    assert!(receipt.complete);
    assert!(!path.exists());
    assert!(store.raw_bytes(&r.source, &UseScope::LongTerm).is_err());
    assert_eq!(
        store
            .resolve(&r, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("retained authorized text")
    );
}
#[cfg(windows)]
#[test]
fn locked_real_blob_stays_pending_until_retry_and_does_not_restore_purged_text() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let r = source(&store, "locked source marker");
    let raw = db
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT blob_json FROM ing_sources WHERE source_key=?1",
                [r.source.idempotency_key()],
                |row| row.get::<_, String>(0),
            )
        })
        .unwrap();
    let blob: BlobReceipt = serde_json::from_str(&raw).unwrap();
    let path = dir.path().join("blobs").join(&blob.relative_path);
    let locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let req = command(&r, false);
    let p = store.apply(&req).unwrap();
    assert!(!p.complete);
    assert_eq!(p.remaining, 1);
    assert!(path.exists());
    assert!(store.resolve(&r, &UseScope::LongTerm).is_err());
    drop(locked);
    assert!(store.apply(&req).unwrap().complete);
    assert!(!path.exists());
    assert!(store.resolve(&r, &UseScope::LongTerm).is_err());
}
