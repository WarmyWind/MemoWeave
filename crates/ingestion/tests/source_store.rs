use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::*;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[test]
fn lifecycle_metadata_survives_content_denial_without_returning_names_text_or_raw_bytes(){
    let temp=tempfile::tempdir().unwrap();let allowed=Arc::new(AtomicBool::new(true));
    let (_,store)=setup(temp.path(),allowed.clone());
    let first=store.accept(record(b"private fixture one"),b"private fixture one").unwrap();
    let second=store.accept(record(b"private fixture two"),b"private fixture two").unwrap();
    let mut temporary=record(b"temporary fixture");temporary.use_scope=UseScope::RunOnly{run_id:RunId::new()};temporary.purpose=ImportPurpose::ThisRun;
    store.accept(temporary,b"temporary fixture").unwrap();
    allowed.store(false,Ordering::SeqCst);
    assert!(store.current(&first.source,&UseScope::LongTerm).is_err());
    let catalog=store.lifecycle_catalog(2).unwrap();assert_eq!(catalog.len(),2);
    assert!(catalog.iter().any(|r|r.source==first.source));assert!(catalog.iter().any(|r|r.source==second.source));
    let json=serde_json::to_string(&catalog).unwrap();
    assert!(!json.contains("private fixture")&&!json.contains("display_name")&&!json.contains("resource")&&!json.contains("content_sha256"));
    assert!(store.lifecycle_catalog(1).is_err(),"bounded catalog must fail rather than silently omit sources");
    assert!(store.lifecycle_catalog(0).is_err());
}
#[test]
fn scoped_read_snapshot_keeps_live_gates_availability_and_revision_checks() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_, store) = setup(temp.path(), allowed.clone());
    let source = store.accept(record(b"snapshot"), b"snapshot").unwrap();
    let text = "第一段 😀 second page";
    let parsed = store
        .publish_representation(
            &source.source,
            &source.revision,
            view(&source, DocumentUnit::Text, text),
            false,
        )
        .unwrap();
    let evidence = reference(&parsed, DocumentUnit::Text, text);
    let _snapshot = store
        .read_snapshot(&parsed.source, &parsed.revision, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(
        store
            .resolve(&evidence, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(text)
    );
    let mut part = evidence.clone();
    part.locator = EvidenceLocator::Text {
        unit: DocumentUnit::Text,
        start_char: 4,
        end_char: 5,
    };
    assert_eq!(
        store
            .resolve(&part, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("😀")
    );
    assert!(
        store
            .resolve(
                &part,
                &UseScope::RunOnly {
                    run_id: RunId::new()
                }
            )
            .is_err()
    );
    allowed.store(false, Ordering::SeqCst);
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_err());
    assert!(store.view(&parsed.source, &UseScope::LongTerm).is_err());
    allowed.store(true, Ordering::SeqCst);
    let mut hidden = parsed.availability.clone();
    hidden.excerpt = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    store.set_availability(&parsed.source, hidden).unwrap();
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_err());
    store
        .set_availability(&parsed.source, parsed.availability.clone())
        .unwrap();
    let current = store.current(&parsed.source, &UseScope::LongTerm).unwrap();
    let revised = store
        .publish_representation(
            &current.source,
            &current.revision,
            view(&current, DocumentUnit::Text, "new revision"),
            false,
        )
        .unwrap();
    assert_ne!(revised.revision, parsed.revision);
    assert_eq!(
        store
            .view(&parsed.source, &UseScope::LongTerm)
            .unwrap()
            .units[0]
            .text,
        "new revision"
    );
    assert_eq!(
        store
            .resolve(&evidence, &UseScope::LongTerm)
            .unwrap()
            .current_revision,
        revised.revision
    );
    assert!(
        store
            .read_snapshot(&parsed.source, &parsed.revision, &UseScope::LongTerm)
            .is_err()
    );
    store
        .set_lifecycle(&parsed.source, SourceLifecycle::Excluded)
        .unwrap();
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_err());
}

fn at(date: &str) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(&format!("{date}T02:00:00Z"))
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
fn record(bytes: &[u8]) -> SourceRecord {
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
            id: "granted-import-fixture".into(),
        },
        display_name: "公开虚构测试材料.md".into(),
        mime_type: "text/markdown".into(),
        content_sha256: format!("{:x}", Sha256::digest(bytes)),
        content_bytes: bytes.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known {
                at: at("2026-10-12"),
            },
            captured_at: at("2026-10-12"),
            received_at: at("2026-11-13"),
            recorded_at: at("2026-11-13"),
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::Background,
        use_scope: UseScope::LongTerm,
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
    }
}
fn setup(path: &Path, allowed: Arc<AtomicBool>) -> (Storage, Arc<SourceStore>) {
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([7; 16]), [9; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let blobs = Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap());
    let source = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        blobs,
        Arc::new(move |_, _| allowed.load(Ordering::SeqCst)),
    ));
    (db, source)
}
fn view(source: &SourceRecord, unit: DocumentUnit, text: &str) -> RepresentationView {
    RepresentationView {
        source: source.source.clone(),
        revision: source.revision.clone(),
        units: vec![ParsedUnit {
            unit,
            text: text.into(),
            audio_range: None,
        }],
        gaps: vec![],
        audio_layout: None,
        image_layout: None,
        extensions: vec![],
    }
}
fn reference(source: &SourceRecord, unit: DocumentUnit, text: &str) -> EvidenceRef {
    EvidenceRef {
        source: source.source.clone(),
        source_revision: source.revision.clone(),
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}

#[test]
fn readable_text_catalog_keeps_revision_and_unicode_boundaries_and_reports_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let text = "原话🧵：不要改成已交付，金额1200.50。";
    let saved = sources
        .accept(record(text.as_bytes()), text.as_bytes())
        .unwrap();
    let parsed = sources
        .publish_representation(
            &saved.source,
            &saved.revision,
            view(&saved, DocumentUnit::Text, text),
            false,
        )
        .unwrap();
    let pending = sources
        .accept(record(b"pending-original"), b"pending-original")
        .unwrap();
    let catalog = sources
        .long_term_text_catalog(10, 10, 4096, || true)
        .unwrap();
    assert!(catalog.complete);
    assert_eq!(catalog.sources, 1);
    assert_eq!(catalog.pending_sources, 1);
    assert_eq!(
        catalog.references,
        vec![reference(&parsed, DocumentUnit::Text, text)]
    );
    assert_eq!(catalog.text_bytes, text.len() as u64);
    assert_eq!(
        sources
            .resolve(&catalog.references[0], &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(text)
    );
    let limited = sources.long_term_text_catalog(10, 10, 1, || true).unwrap();
    assert!(!limited.complete);
    assert!(limited.references.is_empty());
    let other = "第二份确切原话";
    let second = sources
        .accept(record(other.as_bytes()), other.as_bytes())
        .unwrap();
    sources
        .publish_representation(
            &second.source,
            &second.revision,
            view(&second, DocumentUnit::Text, other),
            false,
        )
        .unwrap();
    let changed = sources
        .long_term_text_catalog(10, 10, 4096, || true)
        .unwrap();
    assert_ne!(changed.manifest_sha256, catalog.manifest_sha256);
    assert_eq!(changed.references.len(), 2);
    assert!(
        !sources
            .long_term_text_catalog(1, 10, 4096, || true)
            .unwrap()
            .complete
    );
    sources
        .set_lifecycle(&parsed.source, SourceLifecycle::Deleted)
        .unwrap();
    let remaining = sources
        .long_term_text_catalog(10, 10, 4096, || true)
        .unwrap();
    assert_eq!(remaining.references.len(), 1);
    assert!(
        remaining
            .references
            .iter()
            .all(|r| r.source != parsed.source && r.source != pending.source)
    );
}
#[test]
fn catalog_never_promotes_run_only_or_inaccessible_content_and_rechecks_live_scan() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_, sources) = setup(temp.path(), allowed.clone());
    let text = "仅本次问题的内容";
    let mut input = record(text.as_bytes());
    input.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    input.purpose = ImportPurpose::ThisRun;
    let saved = sources.accept(input, text.as_bytes()).unwrap();
    sources
        .publish_representation(
            &saved.source,
            &saved.revision,
            view(&saved, DocumentUnit::Text, text),
            false,
        )
        .unwrap();
    assert!(
        sources
            .long_term_text_catalog(10, 10, 4096, || true)
            .unwrap()
            .references
            .is_empty()
    );
    let text = "已获准的长期文字";
    let saved = sources
        .accept(record(text.as_bytes()), text.as_bytes())
        .unwrap();
    sources
        .publish_representation(
            &saved.source,
            &saved.revision,
            view(&saved, DocumentUnit::Text, text),
            false,
        )
        .unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    assert!(
        sources
            .long_term_text_catalog(10, 10, 4096, || calls.fetch_add(1, Ordering::SeqCst) == 0)
            .is_err()
    );
    allowed.store(false, Ordering::SeqCst);
    let denied = sources
        .long_term_text_catalog(10, 10, 4096, || true)
        .unwrap();
    assert!(denied.references.is_empty());
    assert_eq!(denied.sources, 0);
    assert_eq!(denied.pending_sources, 0);
}

#[test]
fn one_thousand_concurrent_retransmissions_create_one_receipt_and_one_blob() {
    let temp = tempfile::tempdir().unwrap();
    let (db, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"public receipt fixture";
    let original = record(bytes);
    let start = std::time::Instant::now();
    let threads: Vec<_> = (0..10)
        .map(|_| {
            let store = store.clone();
            let mut input = original.clone();
            std::thread::spawn(move || {
                let mut ids = vec![];
                for retry in 0..100 {
                    input.time.received_at.utc += chrono::Duration::milliseconds(retry);
                    input.time.recorded_at.utc += chrono::Duration::milliseconds(retry);
                    input.revision = RevisionRef {
                        entity_id: EntityId::new(),
                        revision_id: RevisionId::new(),
                        number: 1,
                    };
                    ids.push(
                        store
                            .accept(input.clone(), bytes)
                            .unwrap()
                            .revision
                            .entity_id,
                    );
                }
                ids
            })
        })
        .collect();
    let ids: Vec<_> = threads
        .into_iter()
        .flat_map(|thread| thread.join().unwrap())
        .collect();
    assert!(ids.iter().all(|id| *id == ids[0]));
    let count = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
                r.get::<_, u32>(0)
            })
        })
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(db.memory_seq().unwrap(), 1);
    let receipts = db
        .read_view()
        .query(|c| {
            c.query_map("SELECT result_json FROM sto_commands", [], |r| {
                r.get::<_, String>(0)
            })
        })
        .unwrap();
    // The single-writer receipt must contain identifiers, not another private
    // copy of the source name/text outside ING's lifecycle-owned tables.
    assert_eq!(receipts.len(), 1);
    assert!(receipts.iter().all(|raw| {
        !raw.contains("公开虚构测试材料")
            && serde_json::from_str::<serde_json::Value>(raw)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .all(|key| key == "revision")
    }));
    let blob_count = std::fs::read_dir(temp.path().join("blobs"))
        .unwrap()
        .flat_map(|entry| std::fs::read_dir(entry.unwrap().path()).unwrap())
        .count();
    assert_eq!(blob_count, 1);
    println!(
        "source_retransmissions=1000 unique_sources=1 unique_blobs=1 milliseconds={}",
        start.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(
        store
            .raw_bytes(&original.source, &UseScope::LongTerm)
            .unwrap(),
        bytes
    );
    let mut changed = original.clone();
    changed.display_name = "changed descriptor".into();
    assert!(matches!(
        store.accept(changed, bytes),
        Err(IngestionError::Conflict)
    ));
    let mut wrong_channel = original;
    wrong_channel.resource.channel = Channel::Window;
    assert!(matches!(
        store.accept(wrong_channel, bytes),
        Err(IngestionError::Invalid)
    ));
}

#[test]
fn evidence_input_closure_preserves_readable_immutable_history_and_checks_its_current_authority() {
    let temp = tempfile::tempdir().unwrap();
    let (_, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"historical input control";
    let seed = store.accept(record(bytes), bytes).unwrap();
    let old = store
        .publish_representation(
            &seed.source,
            &seed.revision,
            view(&seed, DocumentUnit::Text, "原始金额100元，尚未核对。"),
            false,
        )
        .unwrap();
    let reference = reference(&old, DocumentUnit::Text, "原始金额100元，尚未核对。");
    store
        .publish_representation(
            &old.source,
            &old.revision,
            view(&old, DocumentUnit::Text, "修订金额200元，尚未核对。"),
            false,
        )
        .unwrap();
    assert_eq!(
        store
            .resolve(&reference, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("原始金额100元，尚未核对。")
    );
    let inputs = store
        .evidence_inputs(&reference, &UseScope::LongTerm, 63)
        .unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].reference, reference);
    let mut availability = store
        .current(&old.source, &UseScope::LongTerm)
        .unwrap()
        .availability;
    availability.excerpt = Availability::Unavailable {
        reason: UnavailableReason::PermissionDenied,
    };
    store.set_availability(&old.source, availability).unwrap();
    assert!(
        store
            .evidence_inputs(&reference, &UseScope::LongTerm, 63)
            .is_err()
    );
}

#[test]
fn nested_dependency_inputs_deduplicate_shared_origins_and_reject_partial_closures() {
    fn make(
        store: &SourceStore,
        text: &str,
        scope: UseScope,
        dependencies: Vec<EvidenceRef>,
    ) -> EvidenceRef {
        let mut source = record(text.as_bytes());
        source.use_scope = scope.clone();
        source.purpose = if matches!(scope, UseScope::LongTerm) {
            ImportPurpose::Background
        } else {
            ImportPurpose::ThisRun
        };
        let source = store.accept(source, text.as_bytes()).unwrap();
        let mut parsed = view(&source, DocumentUnit::Text, text);
        if !dependencies.is_empty() {
            parsed.extensions.push(RepresentationExtension {
                namespace: "OPS.nested_dependency_control".into(),
                schema_version: 1,
                artifact: TextArtifact::Excerpt,
                payload: serde_json::json!({"kind":"authored_nested_control"}),
                dependencies,
            });
        }
        let source = store
            .publish_representation(&source.source, &source.revision, parsed, false)
            .unwrap();
        reference(&source, DocumentUnit::Text, text)
    }
    let temp = tempfile::tempdir().unwrap();
    let (_, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let original = make(
        &store,
        "上游金额125.01元尚未核对。",
        UseScope::LongTerm,
        vec![],
    );
    let middle = make(
        &store,
        "根据上游编写的派生摘要。",
        UseScope::LongTerm,
        vec![original.clone()],
    );
    let scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let last = make(
        &store,
        "本次任务引用摘要及原始依据。",
        scope.clone(),
        vec![middle.clone(), original.clone()],
    );
    let closure = store.evidence_inputs(&last, &scope, 3).unwrap();
    assert_eq!(closure.len(), 3);
    assert_eq!(closure[0].reference, last);
    assert_eq!(closure[0].stored_scope, scope);
    assert_eq!(closure[1].reference, middle);
    assert_eq!(closure[2].reference, original);
    assert_eq!(closure[2].stored_scope, UseScope::LongTerm);
    assert!(store.evidence_inputs(&last, &scope, 2).is_err());
    let mut availability = store
        .current(&original.source, &UseScope::LongTerm)
        .unwrap()
        .availability;
    availability.excerpt = Availability::Unavailable {
        reason: UnavailableReason::PermissionDenied,
    };
    store
        .set_availability(&original.source, availability)
        .unwrap();
    assert!(store.evidence_inputs(&last, &scope, 3).is_err());
}

#[test]
fn received_partial_and_understood_watermarks_keep_original_time_and_positions() {
    let temp = tempfile::tempdir().unwrap();
    let (_, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = "实际来源位置测试".as_bytes();
    let received = store.accept(record(bytes), bytes).unwrap();
    assert_eq!(received.processing, ProcessingState::Received);
    assert!(matches!(
        received.availability.excerpt,
        Availability::Unavailable {
            reason: UnavailableReason::Pending
        }
    ));
    let unit = DocumentUnit::DocxParagraph {
        paragraph_zero_based: 3,
    };
    let text = "原话说明：明天交付。";
    let parsed = store
        .publish_representation(
            &received.source,
            &received.revision,
            view(&received, unit.clone(), text),
            true,
        )
        .unwrap();
    assert_eq!(parsed.processing, ProcessingState::PartiallyParsed);
    assert_eq!(
        store
            .view(&parsed.source, &UseScope::LongTerm)
            .unwrap()
            .gaps
            .len(),
        1
    );
    store
        .mark_understood(&parsed.source, &parsed.revision)
        .unwrap();
    assert_eq!(
        store
            .current(&parsed.source, &UseScope::LongTerm)
            .unwrap()
            .processing,
        ProcessingState::PartiallyParsed
    );
    let resolved = store
        .resolve(&reference(&parsed, unit.clone(), text), &UseScope::LongTerm)
        .unwrap();
    assert_eq!(resolved.exact_text.as_deref(), Some(text));
    assert_eq!(parsed.time, received.time);
    let complete = store
        .publish_representation(
            &parsed.source,
            &parsed.revision,
            view(&parsed, unit, text),
            false,
        )
        .unwrap();
    assert_eq!(complete.processing, ProcessingState::MemoryPending);
    store
        .mark_understood(&complete.source, &complete.revision)
        .unwrap();
    assert_eq!(
        store
            .current(&complete.source, &UseScope::LongTerm)
            .unwrap()
            .processing,
        ProcessingState::Understood
    );
    let duplicate = store
        .publish_representation(
            &parsed.source,
            &parsed.revision,
            view(
                &parsed,
                DocumentUnit::DocxParagraph {
                    paragraph_zero_based: 3,
                },
                text,
            ),
            false,
        )
        .unwrap();
    assert_eq!(duplicate.revision, complete.revision);
    assert!(
        store
            .mark_understood(&parsed.source, &parsed.revision)
            .is_err()
    );
}

#[test]
fn individual_artifact_expiry_and_source_deletion_never_share_one_availability_flag() {
    let temp = tempfile::tempdir().unwrap();
    let (_, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"different representation test";
    let received = store.accept(record(bytes), bytes).unwrap();
    let unit = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let text = "用户说明尚未提交。";
    let mut parsed_view = view(&received, unit.clone(), text);
    parsed_view.audio_layout = Some(AudioLayout {
        samples_per_channel: 16000,
        sample_rate: 16000,
        channels: 1,
    });
    let parsed = store
        .publish_representation(&received.source, &received.revision, parsed_view, false)
        .unwrap();
    let evidence = reference(&parsed, unit, text);
    let mut availability = parsed.availability.clone();
    availability.raw = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    store
        .set_availability(&parsed.source, availability.clone())
        .unwrap();
    assert!(matches!(
        store.raw_bytes(&parsed.source, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Expired))
    ));
    assert_eq!(
        store
            .resolve(&evidence, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(text)
    );
    availability.transcript = Availability::Unavailable {
        reason: UnavailableReason::Deleted,
    };
    store
        .set_availability(&parsed.source, availability)
        .unwrap();
    assert!(matches!(
        store.resolve(&evidence, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Deleted))
    ));
    // The source itself remains readable; removing one representation is not a whole-source delete.
    assert_eq!(
        store
            .current(&parsed.source, &UseScope::LongTerm)
            .unwrap()
            .lifecycle,
        SourceLifecycle::Active
    );
    assert!(
        store
            .view(&parsed.source, &UseScope::LongTerm)
            .unwrap()
            .units
            .is_empty()
    );
    store
        .set_lifecycle(&parsed.source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_err());
    assert!(
        store
            .set_lifecycle(&parsed.source, SourceLifecycle::Active)
            .is_err()
    );
    assert!(store.accept(received, bytes).is_err());
}

#[test]
fn transient_derived_representation_can_depend_on_authorized_long_term_text_without_promotion() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, store) = setup(temp.path(), allowed.clone());
    let bytes = b"public scope control";
    let text = "已授权的长期工作背景，不得提升临时资料的用途。";
    let parent = store.accept(record(bytes), bytes).unwrap();
    let parent = store
        .publish_representation(
            &parent.source,
            &parent.revision,
            view(&parent, DocumentUnit::Text, text),
            false,
        )
        .unwrap();
    let proof = reference(&parent, DocumentUnit::Text, text);
    let scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let mut draft = record(b"temporary derived copy");
    draft.use_scope = scope.clone();
    draft.purpose = ImportPurpose::ThisRun;
    let draft = store.accept(draft, b"temporary derived copy").unwrap();
    let mut representation = view(&draft, DocumentUnit::Text, "仅本次任务的草稿。");
    representation.extensions.push(RepresentationExtension {
        namespace: "OPS.test_scoped_dependency".into(),
        schema_version: 1,
        artifact: TextArtifact::Excerpt,
        payload: serde_json::json!({"kind":"scoped_dependency_control"}),
        dependencies: vec![proof.clone()],
    });
    assert!(
        store.current(&parent.source, &scope).is_err(),
        "direct API scope must stay exact"
    );
    let saved = store
        .publish_representation(&draft.source, &draft.revision, representation, false)
        .unwrap();
    assert!(store.view(&saved.source, &scope).is_ok());
    let rows: i64 = db
        .read_view()
        .query(|c| c.query_row("SELECT COUNT(*) FROM ing_sources", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(rows, 1);
    let other = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    assert!(store.view(&saved.source, &other).is_err());
    assert!(store.view(&saved.source, &UseScope::LongTerm).is_err());
    let temporary_proof = reference(&saved, DocumentUnit::Text, "仅本次任务的草稿。");
    let inputs = store.evidence_inputs(&temporary_proof, &scope, 4).unwrap();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].stored_scope, scope);
    assert_eq!(inputs[1].stored_scope, UseScope::LongTerm);
    assert_eq!(inputs[1].reference, proof);
    assert!(store.evidence_inputs(&temporary_proof, &scope, 1).is_err());
    assert!(store.resolve_dependency(&proof, &scope).is_ok());
    assert!(
        store
            .resolve_dependency(&temporary_proof, &UseScope::LongTerm)
            .is_err()
    );
    assert!(store.resolve_dependency(&temporary_proof, &other).is_err());
    for target_scope in [UseScope::LongTerm, other] {
        let bytes = b"independent target scope";
        let mut target = record(bytes);
        target.use_scope = target_scope.clone();
        target.purpose = if matches!(target_scope, UseScope::LongTerm) {
            ImportPurpose::Background
        } else {
            ImportPurpose::ThisRun
        };
        let target = store.accept(target, bytes).unwrap();
        let mut candidate = view(&target, DocumentUnit::Text, "没有复制临时内容的独立目标。");
        candidate.extensions.push(RepresentationExtension {
            namespace: "OPS.denied_promotion".into(),
            schema_version: 1,
            artifact: TextArtifact::Excerpt,
            payload: serde_json::json!({"kind":"forbidden_dependency"}),
            dependencies: vec![temporary_proof.clone()],
        });
        assert!(
            store
                .publish_representation(&target.source, &target.revision, candidate, false)
                .is_err()
        );
    }
    let mut unavailable = parent.availability.clone();
    unavailable.excerpt = Availability::Unavailable {
        reason: UnavailableReason::PermissionDenied,
    };
    store.set_availability(&parent.source, unavailable).unwrap();
    assert!(store.current(&saved.source, &scope).is_ok());
    assert!(
        store.view(&saved.source, &scope).is_err(),
        "only the upstream parent was withdrawn"
    );
    allowed.store(false, Ordering::SeqCst);
    assert!(store.view(&saved.source, &scope).is_err());
}

#[test]
fn lifecycle_binary_gate_hides_media_before_physical_cleanup_but_keeps_authorized_text() {
    let temp = tempfile::tempdir().unwrap();
    let general = Arc::new(AtomicBool::new(true));
    let (_, store) = setup(temp.path(), general.clone());
    let store = match Arc::try_unwrap(store) {
        Ok(store) => store,
        Err(_) => panic!("fixture should hold one SourceStore owner"),
    };
    let binary = Arc::new(AtomicBool::new(true));
    let gate = binary.clone();
    let store = store.with_binary_access_gate(Arc::new(move |_| gate.load(Ordering::SeqCst)));
    let bytes = b"logical gate test, not real audio";
    let received = store.accept(record(bytes), bytes).unwrap();
    let text = "原件被拒绝后，获准文字继续可读。";
    let unit = DocumentUnit::Text;
    let parsed = store
        .publish_representation(
            &received.source,
            &received.revision,
            view(&received, unit.clone(), text),
            false,
        )
        .unwrap();
    let evidence = reference(&parsed, unit, text);
    assert_eq!(
        store
            .raw_bytes(&parsed.source, &UseScope::LongTerm)
            .unwrap(),
        bytes
    );
    binary.store(false, Ordering::SeqCst);
    assert!(
        store
            .raw_bytes(&parsed.source, &UseScope::LongTerm)
            .is_err()
    );
    assert!(matches!(
        store
            .current(&parsed.source, &UseScope::LongTerm)
            .unwrap()
            .availability
            .raw,
        Availability::Unavailable {
            reason: UnavailableReason::Deleted
        }
    ));
    assert_eq!(
        store
            .resolve(&evidence, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(text)
    );
    let identity = store.lifecycle_identity(&parsed.source).unwrap();
    assert_eq!(identity.source, parsed.source);
    general.store(false, Ordering::SeqCst);
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_err());
    assert_eq!(
        store
            .lifecycle_identity(&parsed.source)
            .unwrap()
            .canonical_group,
        identity.canonical_group
    );
    println!(
        "ING_BINARY_GATE raw_denied_before_cleanup=true text_kept=true metadata_does_not_recurse=true"
    );
}

#[test]
#[ignore = "explicit real SQLCipher scope/dependency performance probe; no model quality claim"]
fn scoped_derived_dependency_performance() {
    use std::time::Instant;
    let temp = tempfile::tempdir().unwrap();
    let (db, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let mut dependencies = vec![];
    for i in 0..8 {
        let bytes = format!("public dependency {i}");
        let source = store
            .accept(record(bytes.as_bytes()), bytes.as_bytes())
            .unwrap();
        let source = store
            .publish_representation(
                &source.source,
                &source.revision,
                view(&source, DocumentUnit::Text, &bytes),
                false,
            )
            .unwrap();
        dependencies.push(reference(&source, DocumentUnit::Text, &bytes));
    }
    let scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let bytes = b"temporary public output";
    let mut source = record(bytes);
    source.use_scope = scope.clone();
    source.purpose = ImportPurpose::ThisRun;
    let source = store.accept(source, bytes).unwrap();
    let mut derived = view(
        &source,
        DocumentUnit::Text,
        "Public derived output, not actual model inference.",
    );
    derived.extensions.push(RepresentationExtension {
        namespace: "OPS.performance".into(),
        schema_version: 1,
        artifact: TextArtifact::Excerpt,
        payload: serde_json::json!({"kind":"performance_control"}),
        dependencies,
    });
    let source = store
        .publish_representation(&source.source, &source.revision, derived, false)
        .unwrap();
    let before = db.memory_seq().unwrap();
    let mut samples = vec![];
    for _ in 0..1000 {
        let at = Instant::now();
        assert_eq!(store.view(&source.source, &scope).unwrap().units.len(), 1);
        samples.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    assert_eq!(db.memory_seq().unwrap(), before);
    println!(
        "SCOPED_DEPENDENCY_PERF {}",
        serde_json::json!({"actual_sqlcipher":true,"build":"debug","derived_scope":"run_only","long_term_dependencies":8,"samples":1000,"p50_ms":samples[499],"p95_ms":samples[949],"p99_ms":samples[989],"read_writes":0,"model_called":false})
    );
    let evidence = reference(
        &source,
        DocumentUnit::Text,
        "Public derived output, not actual model inference.",
    );
    let mut closure_samples = vec![];
    for _ in 0..200 {
        let at = Instant::now();
        let all = store.evidence_inputs(&evidence, &scope, 63).unwrap();
        assert_eq!(all.len(), 9);
        closure_samples.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    closure_samples.sort_by(f64::total_cmp);
    assert_eq!(db.memory_seq().unwrap(), before);
    println!(
        "SCOPED_INPUT_CLOSURE_PERF {}",
        serde_json::json!({"actual_sqlcipher":true,"build":"debug","inputs":9,"samples":200,"p50_ms":closure_samples[99],"p95_ms":closure_samples[189],"p99_ms":closure_samples[197],"model_called":false,"read_writes":0})
    );
}

#[test]
fn run_only_inputs_leave_no_persistent_rows_or_blobs_and_are_removed_at_run_end() {
    let temp = tempfile::tempdir().unwrap();
    let (db, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let run = RunId::new();
    let bytes = b"this-run-only";
    let mut input = record(bytes);
    input.purpose = ImportPurpose::ThisRun;
    input.use_scope = UseScope::RunOnly { run_id: run };
    let saved = store.accept(input, bytes).unwrap();
    assert_eq!(
        store.raw_bytes(&saved.source, &saved.use_scope).unwrap(),
        bytes
    );
    assert!(store.current(&saved.source, &UseScope::LongTerm).is_err());
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM ing_sources", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        0
    );
    assert_eq!(
        std::fs::read_dir(temp.path().join("blobs"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(store.end_run(run).unwrap(), 1);
    assert!(store.current(&saved.source, &saved.use_scope).is_err());
}

#[test]
fn current_permission_and_source_state_apply_to_old_evidence_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, store) = setup(temp.path(), allowed.clone());
    let bytes = b"retained history";
    let saved = store.accept(record(bytes), bytes).unwrap();
    let text = "历史证据仍须今天授权。";
    let unit = DocumentUnit::Text;
    let parsed = store
        .publish_representation(
            &saved.source,
            &saved.revision,
            view(&saved, unit.clone(), text),
            false,
        )
        .unwrap();
    let evidence = reference(&parsed, unit, text);
    allowed.store(false, Ordering::SeqCst);
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_err());
    allowed.store(true, Ordering::SeqCst);
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_ok());
    store
        .set_lifecycle(&saved.source, SourceLifecycle::Excluded)
        .unwrap();
    drop(store);
    drop(db);
    let (_, restored) = setup(temp.path(), allowed);
    assert!(matches!(
        restored.resolve(&evidence, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Excluded))
    ));
}

#[test]
fn image_excerpt_and_raw_integrity_fail_independently() {
    let temp = tempfile::tempdir().unwrap();
    let (db, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"opaque byte-store fixture, not an image decoder test";
    let mut input = record(bytes);
    input.kind = SourceKind::Screen;
    input.resource.channel = Channel::Window;
    input.mime_type = "image/png".into();
    let received = store.accept(input, bytes).unwrap();
    let unit = DocumentUnit::OcrLine { line_zero_based: 0 };
    let text = "屏幕上已经核对的可见文字";
    let mut v = view(&received, unit.clone(), text);
    v.image_layout = Some(ImageLayout {
        width: 640,
        height: 480,
    });
    let parsed = store
        .publish_representation(&received.source, &received.revision, v, false)
        .unwrap();
    let evidence = reference(&parsed, unit, text);
    let mut status = parsed.availability.clone();
    status.image = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    store
        .set_availability(&parsed.source, status.clone())
        .unwrap();
    assert!(matches!(
        store.image_bytes(&parsed.source, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Expired))
    ));
    assert_eq!(
        store
            .resolve(&evidence, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(text)
    );
    assert_eq!(
        store
            .raw_bytes(&parsed.source, &UseScope::LongTerm)
            .unwrap(),
        bytes
    );
    status.excerpt = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    store.set_availability(&parsed.source, status).unwrap();
    assert!(store.resolve(&evidence, &UseScope::LongTerm).is_err());
    assert!(
        store
            .view(&parsed.source, &UseScope::LongTerm)
            .unwrap()
            .units
            .is_empty()
    );
    let raw = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT blob_json FROM ing_sources", [], |r| {
                r.get::<_, String>(0)
            })
        })
        .unwrap();
    let receipt: BlobReceipt = serde_json::from_str(&raw).unwrap();
    let path = temp
        .path()
        .join("blobs")
        .join(receipt.relative_path)
        .canonicalize()
        .unwrap();
    assert!(path.starts_with(temp.path().canonicalize().unwrap()));
    let mut ciphertext = std::fs::read(&path).unwrap();
    *ciphertext.last_mut().unwrap() ^= 1;
    std::fs::write(&path, ciphertext).unwrap();
    assert!(matches!(
        store.raw_bytes(&parsed.source, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::Corrupt))
    ));
    std::fs::remove_file(path).unwrap();
    assert!(matches!(
        store.raw_bytes(&parsed.source, &UseScope::LongTerm),
        Err(IngestionError::Unavailable(UnavailableReason::FileMissing))
    ));
}

#[test]
fn producer_metadata_is_versioned_and_obeys_artifact_availability_and_witness_policy() {
    let temp = tempfile::tempdir().unwrap();
    let (_, store) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"public extension witness";
    let witness = store.accept(record(bytes), bytes).unwrap();
    let witness = store
        .publish_representation(
            &witness.source,
            &witness.revision,
            view(&witness, DocumentUnit::UserStatement, "explicit correction"),
            false,
        )
        .unwrap();
    let dependency = reference(&witness, DocumentUnit::UserStatement, "explicit correction");
    let source = store.accept(record(b"derived"), b"derived").unwrap();
    let mut parsed = view(&source, DocumentUnit::Text, "corrected derived text");
    parsed.extensions.push(RepresentationExtension {
        namespace: "ING.fixture".into(),
        schema_version: 1,
        artifact: TextArtifact::Excerpt,
        payload: serde_json::json!({"text":"corrected derived text"}),
        dependencies: vec![dependency],
    });
    let committed = store
        .publish_representation(&source.source, &source.revision, parsed, false)
        .unwrap();
    assert_eq!(
        store
            .view(&source.source, &source.use_scope)
            .unwrap()
            .extensions
            .len(),
        1
    );
    let evidence = reference(&committed, DocumentUnit::Text, "corrected derived text");
    store
        .set_lifecycle(&witness.source, SourceLifecycle::Excluded)
        .unwrap();
    assert!(store.view(&source.source, &source.use_scope).is_err());
    assert!(store.resolve(&evidence, &source.use_scope).is_err());
    assert_eq!(
        store.raw_bytes(&source.source, &source.use_scope).unwrap(),
        b"derived"
    );
    store
        .set_lifecycle(&witness.source, SourceLifecycle::Active)
        .unwrap();
    let mut availability = committed.availability;
    availability.excerpt = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    store
        .set_availability(&source.source, availability)
        .unwrap();
    let hidden = store.view(&source.source, &source.use_scope).unwrap();
    assert!(hidden.extensions.is_empty() && hidden.units.is_empty());
    let mut legacy = serde_json::to_value(&hidden).unwrap();
    legacy.as_object_mut().unwrap().remove("extensions");
    assert!(
        serde_json::from_value::<RepresentationView>(legacy)
            .unwrap()
            .extensions
            .is_empty()
    );
}
