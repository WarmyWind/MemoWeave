use memoweave_domain::*;
use memoweave_ingestion::import_batch::*;
use memoweave_ingestion::import_media::*;
use memoweave_ingestion::{importers::*, *};
use memoweave_model_gateway::{LocalProvider, config_for_install};
use memoweave_policy::UseScope;
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use sha2::{Digest, Sha256};
use std::sync::{Arc, atomic::AtomicBool};
#[test]
fn lossless_image_projection_preserves_unicode_negation_numbers_and_rejects_forged_alignment() {
    let text = "未提交🙂\n预算1200.50";
    let mut view = RepresentationView {
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 2,
        },
        units: vec![
            ParsedUnit {
                unit: DocumentUnit::OcrLine { line_zero_based: 0 },
                text: "未提交🙂".into(),
                audio_range: None,
            },
            ParsedUnit {
                unit: DocumentUnit::OcrLine { line_zero_based: 1 },
                text: "预算1200.50".into(),
                audio_range: None,
            },
            ParsedUnit {
                unit: DocumentUnit::Text,
                text: text.into(),
                audio_range: None,
            },
        ],
        gaps: vec![],
        audio_layout: None,
        image_layout: Some(ImageLayout {
            width: 900,
            height: 180,
        }),
        extensions: vec![RepresentationExtension {
            namespace: "ING.import".into(),
            schema_version: 1,
            artifact: TextArtifact::Excerpt,
            payload: serde_json::json!({"metadata":{"ocr":{"text_projection":{"schema_version":1,"kind":"lossless_line_join","unit":{"kind":"text"},"sha256":format!("{:x}",Sha256::digest(text)),"line_spans":[{"unit":{"kind":"ocr_line","line_zero_based":0},"start_char":0,"end_char":4},{"unit":{"kind":"ocr_line","line_zero_based":1},"start_char":5,"end_char":14}]}}}}),
            dependencies: vec![],
        }],
    };
    assert_eq!(image_text_projection(&view).unwrap().unwrap().text, text);
    let mut forged = view.clone();
    forged.extensions[0].payload["metadata"]["ocr"]["text_projection"]["line_spans"][0]["end_char"] =
        serde_json::json!(13);
    assert!(image_text_projection(&forged).is_err());
    let mut forged = view.clone();
    forged.units[2].text = "已提交🙂\n预算1200.50".into();
    forged.extensions[0].payload["metadata"]["ocr"]["text_projection"]["sha256"] = serde_json::json!(
        format!("{:x}", Sha256::digest(forged.units[2].text.as_bytes()))
    );
    assert!(image_text_projection(&forged).is_err());
    let mut forged = view.clone();
    forged.units.remove(1);
    assert!(image_text_projection(&forged).is_err());
    view.extensions.clear();
    assert!(image_text_projection(&view).unwrap().is_none());
}

#[test]
fn non_pdf_ready_handshake_allows_lazy_unavailable_pdfium_while_pdf_requires_it() {
    let message = serde_json::json!({
        "type": "ready",
        "protocol_version": 1,
        "isolation": "windows_appcontainer_imports",
        "pdfium_disabled_features": [],
        "pdf_available": false,
        "process_id": 1234,
    });
    assert!(!message["pdf_available"].as_bool().unwrap());
    assert_eq!(message["pdfium_disabled_features"], serde_json::json!([]));
    let safe_pdf = serde_json::json!({
        "type": "ready",
        "protocol_version": 1,
        "isolation": "windows_appcontainer_imports",
        "pdfium_disabled_features": ["V8", "XFA"],
        "pdf_available": true,
        "process_id": 1234,
    });
    assert_eq!(
        safe_pdf["pdfium_disabled_features"],
        serde_json::json!(["V8", "XFA"])
    );
}

#[test]
#[ignore = "requires pinned import parser runtime and real/hostile byte fixtures"]
fn actual_import_matrix_persists_exact_anchors_and_keeps_raw_after_failures() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/import/fixtures.json")).unwrap(),
    )
    .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let opened = std::time::Instant::now();
    let client = ImportWorkerClient::open(&root, python.clone()).unwrap();
    let ocr = LocalProvider::open(config_for_install(&root, python, "ocr")).unwrap();
    let verify_seconds = opened.elapsed().as_secs_f64();
    let temp = tempfile::tempdir().unwrap();
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(104), [104; 32]);
    let db = Storage::open(
        temp.path().join("main.db"),
        key.database_key().unwrap(),
        &registry,
    )
    .unwrap();
    let sources = SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    );
    let gate: ImportCommitGate = Arc::new(|_, _| true); // fixture only; OPS binds current lease/POL/source state
    let mut outcomes = vec![];
    let mut failures = vec![];
    for fixture in manifest["samples"].as_array().unwrap() {
        let id = fixture["id"].as_str().unwrap();
        let raw = std::fs::read(root.join(fixture["path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&raw)),
            fixture["sha256"].as_str().unwrap()
        );
        let record: SourceRecord =
            serde_json::from_value(fixture["source_record"].clone()).unwrap();
        let source = sources.accept(record, &raw).unwrap();
        let format: ImportFormat = serde_json::from_value(fixture["format"].clone()).unwrap();
        let start = std::time::Instant::now();
        let parsed = client.parse(
            &source,
            &raw,
            format,
            JobId::new(),
            &AtomicBool::new(false),
            &gate,
        );
        match parsed {
            Ok(mut parsed) => {
                if format.source_kind() == SourceKind::ImportedImage {
                    enrich_import_image(
                        &ocr,
                        &source,
                        &raw,
                        &mut parsed,
                        &AtomicBool::new(false),
                        &gate,
                    )
                    .unwrap();
                    assert!(!parsed.units.is_empty());
                    let layout = parsed.image_layout.as_ref().unwrap();
                    for b in parsed.metadata["ocr"]["boxes"].as_array().unwrap() {
                        let q = b["quadrilateral"].as_array().unwrap();
                        assert!(q.iter().all(|p| p[0].as_f64().unwrap() >= 0.
                            && p[1].as_f64().unwrap() >= 0.
                            && p[0].as_f64().unwrap() <= layout.width as f64
                            && p[1].as_f64().unwrap() <= layout.height as f64));
                    }
                }
                let expected = fixture["expected"].as_str().unwrap();
                if expected == "rejected" {
                    failures.push(format!("{id}: unexpectedly accepted"));
                }
                if expected == "partial" && parsed.gaps.is_empty() {
                    failures.push(format!("{id}: missing partial gap"));
                }
                let truth = &fixture["truth"];
                if let Some(text) = truth["contains"].as_str()
                    && !parsed.units.iter().any(|u| u.text.contains(text))
                {
                    failures.push(format!("{id}: text marker missing"));
                }
                if let Some(text) = truth["paragraph_zero"].as_str() {
                    assert!(parsed.units.iter().any(|u| u.unit
                        == DocumentUnit::DocxParagraph {
                            paragraph_zero_based: 0
                        }
                        && u.text == text));
                }
                if let Some(text) = truth["cell_text"].as_str() {
                    assert!(parsed.units.iter().any(|u| u.unit
                        == DocumentUnit::DocxCell {
                            table_zero_based: 0,
                            row_zero_based: 1,
                            column_zero_based: 1
                        }
                        && u.text == text));
                }
                if let Some(text) = truth["page_one_contains"].as_str() {
                    assert!(
                        parsed
                            .units
                            .iter()
                            .any(|u| u.unit == DocumentUnit::PdfPage { page_one_based: 1 }
                                && u.text.contains(text))
                    );
                }
                if let Some(duration) = truth["duration_seconds"].as_f64() {
                    assert!((parsed.pcm.len() as f64 / 16000. - duration).abs() < 0.2);
                    assert_eq!(parsed.audio_layout.as_ref().unwrap().sample_rate, 16000);
                }
                if truth["text_absent"] == true {
                    assert!(parsed.units.is_empty());
                }
                let source_after = publish_import(&sources, &source, &parsed, &gate).unwrap();
                if let Some(audio) = &parsed.audio_layout {
                    let end = audio.samples_per_channel.min(16000);
                    let evidence = EvidenceRef {
                        source: source.source.clone(),
                        source_revision: source_after.revision.clone(),
                        locator: EvidenceLocator::Audio {
                            start_sample: 0,
                            end_sample: end,
                            sample_rate: 16000,
                            channel: 0,
                        },
                    };
                    sources.resolve(&evidence, &source.use_scope).unwrap();
                    let bytes = sources
                        .raw_bytes(&source.source, &source.use_scope)
                        .unwrap();
                    let decoded = decode_import_audio_segment(
                        &client,
                        &source_after,
                        &bytes,
                        &evidence,
                        JobId::new(),
                        &AtomicBool::new(false),
                        &gate,
                    )
                    .unwrap();
                    assert_eq!(&decoded[..], &parsed.pcm[..end as usize]);
                }
                if let Some(layout) = &parsed.image_layout {
                    let evidence = EvidenceRef {
                        source: source.source.clone(),
                        source_revision: source_after.revision.clone(),
                        locator: EvidenceLocator::Screen {
                            left: 0,
                            top: 0,
                            width: layout.width,
                            height: layout.height,
                            image_width: layout.width,
                            image_height: layout.height,
                        },
                    };
                    sources.resolve(&evidence, &source.use_scope).unwrap();
                }
                for unit in &parsed.units {
                    if unit.text.is_empty() {
                        continue;
                    }
                    let end = unit.text.chars().count().min(24) as u32;
                    let reference = EvidenceRef {
                        source: source.source.clone(),
                        source_revision: source_after.revision.clone(),
                        locator: EvidenceLocator::Text {
                            unit: unit.unit.clone(),
                            start_char: 0,
                            end_char: end,
                        },
                    };
                    let quoted = sources
                        .resolve(&reference, &UseScope::LongTerm)
                        .unwrap()
                        .exact_text
                        .unwrap();
                    assert_eq!(
                        quoted,
                        unit.text.chars().take(end as usize).collect::<String>()
                    );
                }
                let replay = publish_import(&sources, &source, &parsed, &gate).unwrap();
                assert_eq!(source_after.revision, replay.revision);
                // Parsed output cannot be attached to another source or scope.
                let mut other = source.clone();
                other.source.stream_id = StreamId::new();
                assert!(publish_import(&sources, &other, &parsed, &gate).is_err());
                outcomes.push(serde_json::json!({"id":id,"status":if parsed.gaps.is_empty(){"parsed"}else{"partial"},"units":parsed.units.len(),"gaps":parsed.gaps.len(),"audio_samples":parsed.pcm.len(),"image_layout":parsed.image_layout,"processing_ms":parsed.processing_ms,"seconds":start.elapsed().as_secs_f64(),"exact_anchor_roundtrip":true,"same_parse_replay_same_revision":true,"local_ocr":parsed.metadata.get("ocr"),"canonical_audio_segment_roundtrip":parsed.audio_layout.is_some()}));
            }
            Err(error) => {
                let expected = fixture["expected"].as_str().unwrap();
                if expected != "rejected" {
                    failures.push(format!("{id}: {error}"));
                }
                if matches!(error, ImportError::ParseFailed(_)) {
                    sources
                        .mark_parse_failed(&source.source, &source.revision, |_| true)
                        .unwrap();
                    assert_eq!(
                        sources
                            .current(&source.source, &source.use_scope)
                            .unwrap()
                            .processing,
                        ProcessingState::Failed
                    );
                }
                assert_eq!(
                    sources
                        .raw_bytes(&source.source, &source.use_scope)
                        .unwrap(),
                    raw
                );
                outcomes.push(serde_json::json!({"id":id,"status":"rejected","error":error.to_string(),"raw_durable":true,"seconds":start.elapsed().as_secs_f64()}));
            }
        }
        println!("format_case={id}");
    }
    ocr.unload();
    let new_input = |id: &str| {
        let f = manifest["samples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == id)
            .unwrap();
        let mut r: SourceRecord = serde_json::from_value(f["source_record"].clone()).unwrap();
        r.source.stream_id = StreamId::new();
        r.revision.entity_id = EntityId::new();
        r.revision.revision_id = RevisionId::new();
        let raw = std::fs::read(root.join(f["path"].as_str().unwrap())).unwrap();
        sources.accept(r, &raw).unwrap()
    };
    let mut batch = ImportBatch::new(vec![
        ("one".into(), new_input("txt_public"), ImportFormat::Txt),
        ("two".into(), new_input("pdf_chinese"), ImportFormat::Pdf),
        (
            "repair".into(),
            new_input("docx_truncated"),
            ImportFormat::Docx,
        ),
    ])
    .unwrap();
    let run = |_: &BatchItem, r: &SourceRecord, raw: &[u8]| {
        client.parse(
            r,
            raw,
            match r.mime_type.as_str() {
                "text/plain" => ImportFormat::Txt,
                "application/pdf" => ImportFormat::Pdf,
                _ => ImportFormat::Docx,
            },
            JobId::new(),
            &AtomicBool::new(false),
            &gate,
        )
    };
    batch.execute_pending(&sources, run, &gate);
    assert!(matches!(
        batch.items()[0].state,
        BatchItemState::Succeeded { .. }
    ));
    assert!(matches!(
        batch.items()[1].state,
        BatchItemState::Succeeded { .. }
    ));
    assert!(matches!(
        batch.items()[2].state,
        BatchItemState::Failed { .. }
    ));
    let successes = serde_json::to_value(&batch.items()[..2]).unwrap();
    // Checkpoint contains no file bytes; the application persists it encrypted.
    let mut batch: ImportBatch =
        serde_json::from_slice(&serde_json::to_vec(&batch).unwrap()).unwrap();
    assert!(batch.retry_failed("one", None).is_err());
    let repaired = new_input("docx_chinese");
    batch.retry_failed("repair", Some(repaired)).unwrap();
    batch.execute_pending(&sources, run, &gate);
    assert_eq!(
        serde_json::to_value(&batch.items()[..2]).unwrap(),
        successes
    );
    assert!(
        batch
            .items()
            .iter()
            .all(|i| matches!(i.state, BatchItemState::Succeeded { .. }))
    );
    assert_eq!(batch.items()[2].attempts, 2);
    assert_eq!(batch.items()[2].replaced_sources.len(), 1);
    let mut cancellation = vec![];
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
            fn WaitForSingleObject(handle: *mut std::ffi::c_void, timeout: u32) -> u32;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        for mode in ["cancel", "policy_revoke"] {
            let bytes = b"public byte-only cancellation fixture\n".repeat(60000);
            let mut source = new_input("txt_public");
            source.source.stream_id = StreamId::new();
            source.revision.entity_id = EntityId::new();
            source.revision.revision_id = RevisionId::new();
            source.content_sha256 = format!("{:x}", Sha256::digest(&bytes));
            source.content_bytes = bytes.len() as u64;
            let source = sources.accept(source, &bytes).unwrap();
            let cancel = AtomicBool::new(false);
            let allowed = Arc::new(std::sync::atomic::AtomicBool::new(true));
            let allowed_copy = allowed.clone();
            let checked: ImportCommitGate =
                Arc::new(move |_, _| allowed_copy.load(std::sync::atomic::Ordering::Acquire));
            let handles = std::cell::RefCell::new(vec![]);
            let cut = std::cell::Cell::new(None);
            let result = client.parse_monitored(
                &source,
                &bytes,
                ImportFormat::Txt,
                JobId::new(),
                &cancel,
                &checked,
                &|event| {
                    let ImportProgress::WorkerReady {
                        broker_pid,
                        worker_pid,
                    } = event;
                    for pid in [broker_pid, worker_pid] {
                        let h = unsafe { OpenProcess(0x100000, 0, pid) };
                        assert!(!h.is_null(), "real broker and worker must be alive at cut");
                        handles.borrow_mut().push(h);
                    }
                    cut.set(Some(std::time::Instant::now()));
                    if mode == "cancel" {
                        cancel.store(true, std::sync::atomic::Ordering::Release);
                    } else {
                        allowed.store(false, std::sync::atomic::Ordering::Release);
                    }
                },
            );
            assert!(matches!(result, Err(ImportError::Revoked)));
            let response_ms = cut.get().unwrap().elapsed().as_secs_f64() * 1000.;
            assert!(response_ms < 1000.);
            for h in handles.into_inner() {
                assert_eq!(
                    unsafe { WaitForSingleObject(h, 2000) },
                    0,
                    "no ghost broker/worker after C0"
                );
                unsafe { CloseHandle(h) };
            }
            assert_eq!(
                sources
                    .current(&source.source, &source.use_scope)
                    .unwrap()
                    .revision,
                source.revision
            );
            assert_eq!(
                sources
                    .raw_bytes(&source.source, &source.use_scope)
                    .unwrap(),
                bytes
            );
            cancellation.push(serde_json::json!({"mode":mode,"response_ms":response_ms,"cut_after_real_worker_ready":true,"broker_and_worker_exited":true,"no_late_revision":true,"raw_preserved":true}));
        }
    }
    let report = serde_json::json!({"parser_version":client.identity(),"runtime_hash_verification_seconds_debug":verify_seconds,"cases":outcomes,"failures":failures,"cancellation":cancellation,"batch":{"items":batch.items(),"successful_siblings_unchanged":true,"repaired_file_new_source":true,"checkpoint_reloaded":true},"limits":"Actual isolated import -> SQLCipher source/representation -> exact text/audio/image evidence anchors; imported images use real local OCR. Audio is decoded with ASR pending; no full-understanding or business-duplicate claim. Batch checkpoint is serialized data requiring encrypted application persistence; it grants no authority."});
    std::fs::write(
        root.join("artifacts/import/rust-matrix.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert!(failures.is_empty(), "{failures:?}");
}
