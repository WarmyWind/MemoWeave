use super::*;
use memoweave_domain::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[path = "text_fallback_tests.rs"]
mod fallback;

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![];
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![255; width as usize * height as usize * 4])
            .unwrap();
    }
    bytes
}
fn record(bytes: &[u8]) -> SourceRecord {
    let at = TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-11-13T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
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
        kind: SourceKind::Screen,
        resource: Resource {
            channel: Channel::Window,
            id: "explicit-public-window-test".into(),
        },
        display_name: "公开截图测试".into(),
        mime_type: "image/png".into(),
        content_sha256: format!("{:x}", Sha256::digest(bytes)),
        content_bytes: bytes.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: at.clone() },
            captured_at: at.clone(),
            received_at: at.clone(),
            recorded_at: at,
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::Background,
        use_scope: UseScope::LongTerm,
        availability: SourceAvailability {
            raw: Availability::Available,
            transcript: Availability::Unavailable {
                reason: UnavailableReason::NotCollected,
            },
            excerpt: Availability::Unavailable {
                reason: UnavailableReason::Pending,
            },
            image: Availability::Available,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    }
}
fn frame(width: u32, height: u32) -> ParseFrame {
    ParseFrame {
        operation_id: JobId::new(),
        window: WindowSession {
            session_id: RunId::new(),
            hwnd: 1,
            process_id: 1,
            process_created_100ns: "123".into(),
            instance_nonce: "0123456789abcdef0123456789abcdef".into(),
        },
        viewport: PixelRect {
            left: -500,
            top: 100,
            width,
            height,
        },
        region: None,
        regions: vec![],
        display_scale: None,
        document_zoom: None,
    }
}
fn gate() -> ScreenCommitGate {
    Arc::new(|_, _, _| true)
}
struct Stub {
    calls: Arc<AtomicUsize>,
    mode: u8,
    revoked: Arc<AtomicBool>,
}
impl ModelProvider for Stub {
    fn capability(&self) -> Capability {
        Capability::Ocr
    }
    fn model_identity(&self) -> &str {
        "test-only-fixed-ocr"
    }
    fn infer(&self, r: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.mode == 1 {
            return Err(InferenceError::NotReady("test failure".into()));
        }
        if self.mode == 2 {
            self.revoked.store(true, Ordering::SeqCst);
        }
        let InferenceInput::Image { encoded_base64, .. } = &r.input else {
            panic!()
        };
        let (w, h, _) = decode_png(&STANDARD.decode(encoded_base64).unwrap()).unwrap();
        let line = OcrLine {
            text: "预算 1200.50 元，周五交付 API v2。".into(),
            quadrilateral: [
                [1., 2.],
                [w as f32 - 1., 2.],
                [w as f32 - 1., h as f32 - 2.],
                [1., h as f32 - 2.],
            ],
            score: 0.92,
        };
        Ok(InferenceResult {
            request_id: r.request_id,
            model_identity: if self.mode == 3 {
                "stale".into()
            } else {
                r.model_identity.clone()
            },
            input_revision: r.input_revision.clone(),
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output: InferenceOutput::Ocr {
                lines: vec![line],
                image_width: w,
                image_height: h,
            },
            processing_ms: 1,
            warnings: vec![],
        })
    }
}
fn stub(mode: u8) -> (VisibleTextParser, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let revoked = Arc::new(AtomicBool::new(false));
    (
        VisibleTextParser::new(Arc::new(Stub {
            calls: calls.clone(),
            mode,
            revoked: revoked.clone(),
        }))
        .unwrap(),
        calls,
        revoked,
    )
}

#[test]
fn region_ocr_retains_raw_digits_and_exact_image_and_negative_monitor_coordinates() {
    let png = png_bytes(100, 80);
    let source = record(&png);
    let (parser, calls, _) = stub(0);
    let mut f = frame(100, 80);
    f.region = Some(PixelRect {
        left: 20,
        top: 10,
        width: 60,
        height: 40,
    });
    let doc = parser.parse(&source, &png, f, vec![], &gate()).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(doc.blocks.len(), 1);
    let b = &doc.blocks[0];
    assert!(b.text.contains("1200.50"));
    assert_eq!(b.bounds.left, 21);
    assert_eq!(b.bounds.top, 12);
    assert_eq!(b.physical_bounds.left, -479);
    assert_eq!(b.physical_bounds.top, 112);
    assert_eq!(doc.image_sha256, source.content_sha256);
    assert_eq!(doc.gaps, vec!["outside_parsed_region_unknown"]);
    assert!(!parser.complex_layout_supported());
}
#[test]
fn visible_uia_is_preferred_and_no_full_document_or_external_fallback_exists() {
    let png = png_bytes(100, 80);
    let source = record(&png);
    let (parser, calls, _) = stub(1);
    let f = frame(100, 80);
    let text = VisibleText {
        text: "只看见这句话 42".into(),
        bounds: PixelRect {
            left: -490,
            top: 110,
            width: 70,
            height: 20,
        },
        origin: VisibleTextOrigin::UiaVisibleRange,
        confidence: None,
    };
    let doc = parser
        .parse(&source, &png, f.clone(), vec![text.clone()], &gate())
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(doc.blocks[0].text, text.text);
    assert_eq!(doc.model_identity, None);
    let mut outside = text;
    outside.bounds.left = -501;
    assert!(
        parser
            .parse(&source, &png, f, vec![outside], &gate())
            .is_err()
    );
}
#[test]
fn local_failure_is_a_gap_and_late_or_mismatched_results_are_rejected() {
    let png = png_bytes(100, 80);
    let source = record(&png);
    let (parser, calls, _) = stub(1);
    let doc = parser
        .parse(&source, &png, frame(100, 80), vec![], &gate())
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(doc.blocks.is_empty());
    assert!(doc.gaps.contains(&"local_ocr_unavailable".into()));
    let (parser, _, revoked) = stub(2);
    let live: ScreenCommitGate = Arc::new(move |_, _, _| !revoked.load(Ordering::SeqCst));
    assert!(matches!(
        parser.parse(&source, &png, frame(100, 80), vec![], &live),
        Err(ScreenError::Revoked)
    ));
    let (parser, _, _) = stub(3);
    assert!(
        parser
            .parse(&source, &png, frame(100, 80), vec![], &gate())
            .is_err()
    );
}
#[test]
fn toolbar_noise_is_distinct_from_body_numbers_and_scroll_never_proves_editing() {
    let png = png_bytes(100, 80);
    let source = record(&png);
    let (parser, _, _) = stub(0);
    let mut f = frame(100, 80);
    f.regions = vec![
        TextRegion {
            area: PixelRect {
                left: 0,
                top: 0,
                width: 100,
                height: 20,
            },
            role: BlockRole::Chrome,
        },
        TextRegion {
            area: PixelRect {
                left: 0,
                top: 20,
                width: 100,
                height: 60,
            },
            role: BlockRole::Body,
        },
    ];
    let text = |s: &str, y| VisibleText {
        text: s.into(),
        bounds: PixelRect {
            left: -490,
            top: 100 + y,
            width: 80,
            height: 10,
        },
        origin: VisibleTextOrigin::UiaVisibleRange,
        confidence: None,
    };
    let before = parser
        .parse(
            &source,
            &png,
            f.clone(),
            vec![text("10:20", 2), text("预算1200", 30)],
            &gate(),
        )
        .unwrap();
    let after = parser
        .parse(
            &source,
            &png,
            f.clone(),
            vec![text("10:21", 2), text("预算1200", 30)],
            &gate(),
        )
        .unwrap();
    let difference = compare_visible(&before, &after);
    assert!(difference.chrome_changed);
    assert!(!difference.body_changed);
    assert!(!difference.business_action_proven);
    let after = parser
        .parse(
            &source,
            &png,
            f,
            vec![text("10:21", 2), text("预算1201", 30)],
            &gate(),
        )
        .unwrap();
    assert!(compare_visible(&before, &after).body_changed);
    let mut scrolled = after;
    scrolled.document_zoom = Some(1.25);
    assert!(!compare_visible(&before, &scrolled).comparable_viewport);
    assert!(!compare_visible(&before, &scrolled).business_action_proven);
}
#[test]
fn published_ocr_keeps_text_evidence_when_image_expires_and_blocks_late_commits() {
    let temp = tempfile::tempdir().unwrap();
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([61; 16]), [22; 32]);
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
    let png = png_bytes(100, 80);
    let source = sources.accept(record(&png), &png).unwrap();
    let (parser, _, _) = stub(0);
    let doc = parser
        .parse(&source, &png, frame(100, 80), vec![], &gate())
        .unwrap();
    let denied: ScreenCommitGate = Arc::new(|_, _, _| false);
    assert!(publish_text(&sources, &source, &doc, &denied).is_err());
    assert_eq!(
        sources
            .current(&source.source, &source.use_scope)
            .unwrap()
            .revision
            .number,
        1
    );
    let parsed = publish_text(&sources, &source, &doc, &gate()).unwrap();
    let view = sources.view(&source.source, &source.use_scope).unwrap();
    assert_eq!(view.extensions[0].namespace, "SCR.visible");
    let projection = memoweave_ingestion::import_media::image_text_projection(&view)
        .unwrap()
        .unwrap();
    assert_eq!(
        projection.text,
        doc.blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let mut forged = view.clone();
    let extension = forged
        .extensions
        .iter_mut()
        .find(|e| e.namespace == "SCR.text_projection")
        .unwrap();
    extension.payload["line_spans"][0]["end_char"] = serde_json::json!(99999);
    assert!(memoweave_ingestion::import_media::image_text_projection(&forged).is_err());
    let reference = EvidenceRef {
        source: source.source.clone(),
        source_revision: parsed.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::OcrLine { line_zero_based: 0 },
            start_char: 0,
            end_char: 2,
        },
    };
    assert_eq!(
        sources
            .resolve(&reference, &source.use_scope)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("预算")
    );
    let mut availability = parsed.availability;
    availability.image = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    availability.raw = availability.image.clone();
    sources
        .set_availability(&source.source, availability)
        .unwrap();
    assert!(
        sources
            .image_bytes(&source.source, &source.use_scope)
            .is_err()
    );
    assert_eq!(
        sources
            .resolve(&reference, &source.use_scope)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("预算")
    );
    assert_eq!(
        sources
            .view(&source.source, &source.use_scope)
            .unwrap()
            .extensions
            .len(),
        2
    );
}

#[test]
#[ignore = "requires pinned actual local OCR, explicit public quality manifest, and AppContainer"]
fn actual_local_ocr_public_views_and_numeric_fixtures() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let provider = Arc::new(LocalProvider::open(config_for_install(&root, python, "ocr")).unwrap());
    let parser = VisibleTextParser::new(provider.clone()).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/screen/ocr-quality-manifest.json")).unwrap(),
    )
    .unwrap();
    let mut reports = vec![];
    for row in manifest["samples"].as_array().unwrap() {
        let bytes = std::fs::read(root.join(row["path"].as_str().unwrap())).unwrap();
        let mut input = record(&bytes);
        input.provenance = Some(SourceProvenance {
            public_source_url: manifest["public_source"]["url"].as_str().map(String::from),
            license: manifest["public_source"]["license"]
                .as_str()
                .map(String::from),
            original_time: OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            simulation_override: Some(input.time.occurred.clone()),
        });
        assert_eq!(input.content_sha256, row["sha256"].as_str().unwrap());
        let (w, h, _) = decode_png(&bytes).unwrap();
        let mut f = frame(w, h);
        f.region = serde_json::from_value(row["region"].clone()).unwrap();
        f.display_scale = Some(1.0);
        f.document_zoom = row["zoom"].as_f64().map(|n| n as f32);
        let start = std::time::Instant::now();
        let doc = parser.parse(&input, &bytes, f, vec![], &gate()).unwrap();
        reports.push(serde_json::json!({"id":row["id"],"seconds":start.elapsed().as_secs_f64(),"document":doc}));
    }
    std::fs::write(
        root.join("artifacts/screen/ocr-quality-results.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"model_identity":provider.model_identity(),"results":reports}),
        )
        .unwrap(),
    )
    .unwrap();
    provider.unload();
    assert_eq!(reports.len(), manifest["samples"].as_array().unwrap().len());
}

fn retained_source_store(
    path: &std::path::Path,
    clock: Arc<std::sync::atomic::AtomicI64>,
) -> (Storage, SourceStore, Arc<BlobStore>) {
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    registry
        .register(memoweave_ingestion::binary_retention_migration())
        .unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(115), [115; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let blobs = Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap());
    let sources = SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        blobs.clone(),
        Arc::new(|_, _| true),
    )
    .with_binary_retention(Arc::new(move || clock.load(Ordering::Acquire)))
    .unwrap();
    (db, sources, blobs)
}
#[test]
fn ordinary_frame_physical_expiry_preserves_text_and_keyframes_require_explicit_policy() {
    use crate::keyframes::*;
    let temp = tempfile::tempdir().unwrap();
    let png = png_bytes(100, 80);
    let input = record(&png);
    let captured = input.time.captured_at.utc.timestamp_millis();
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(captured));
    let (db, sources, blobs) = retained_source_store(temp.path(), clock.clone());
    let ordinary = sources.accept(input.clone(), &png).unwrap();
    let plan = schedule_frame_retention(
        &sources,
        &ordinary,
        captured,
        FrameRetention::Ordinary,
        |_, _| true,
    )
    .unwrap();
    assert_eq!(plan.expires_ms, captured + 300000);
    assert!(
        schedule_frame_retention(
            &sources,
            &ordinary,
            captured + 1,
            FrameRetention::Ordinary,
            |_, _| true
        )
        .is_err()
    );
    let (parser, _, _) = stub(0);
    let doc = parser
        .parse(&ordinary, &png, frame(100, 80), vec![], &gate())
        .unwrap();
    let parsed = publish_text(&sources, &ordinary, &doc, &gate()).unwrap();
    let witness = EvidenceRef {
        source: parsed.source.clone(),
        source_revision: parsed.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::OcrLine { line_zero_based: 0 },
            start_char: 0,
            end_char: 2,
        },
    };
    let mut input = input.clone();
    input.source.stream_id = StreamId::new();
    input.revision.entity_id = EntityId::new();
    input.revision.revision_id = RevisionId::new();
    let keyframe = sources.accept(input.clone(), &png).unwrap();
    let key_policy = FrameRetention::Keyframe {
        policy_id: "explicit-window-policy-v1".into(),
        keep_ms: 600000,
    };
    assert!(
        schedule_frame_retention(&sources, &keyframe, captured, key_policy.clone(), |_, _| {
            false
        })
        .is_err()
    );
    schedule_frame_retention(&sources, &keyframe, captured, key_policy, |r, p| {
        r.source == keyframe.source && matches!(p.policy, FrameRetention::Keyframe { .. })
    })
    .unwrap();
    input.source.stream_id = StreamId::new();
    input.revision.entity_id = EntityId::new();
    input.revision.revision_id = RevisionId::new();
    let unapproved = sources.accept(input, &png).unwrap();
    assert!(
        schedule_frame_retention(
            &sources,
            &unapproved,
            captured,
            FrameRetention::Keyframe {
                policy_id: "model-says-important".into(),
                keep_ms: 600000
            },
            |_, _| false
        )
        .is_err()
    );
    schedule_frame_retention(
        &sources,
        &unapproved,
        captured,
        FrameRetention::Ordinary,
        |_, _| true,
    )
    .unwrap();
    assert_eq!(blobs.inspect_orphans(&Default::default()).unwrap().len(), 3);
    clock.store(captured + 300000, Ordering::Release);
    // Reads deny immediately at deadline, even before the background sweep.
    assert!(matches!(
        sources.image_bytes(&ordinary.source, &ordinary.use_scope),
        Err(IngestionError::Unavailable(UnavailableReason::Expired))
    ));
    assert_eq!(
        sources
            .resolve(&witness, &ordinary.use_scope)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("预算")
    );
    assert_eq!(sources.sweep_binary_expiry(captured + 300000).unwrap(), 2);
    assert_eq!(blobs.inspect_orphans(&Default::default()).unwrap().len(), 1);
    assert_eq!(
        sources
            .image_bytes(&keyframe.source, &keyframe.use_scope)
            .unwrap(),
        png
    );
    let null_count: i64 = db
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT count(*) FROM ing_sources WHERE blob_json IS NULL",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(null_count, 2);
    assert!(
        sources
            .set_availability(&ordinary.source, ordinary.availability.clone())
            .is_err()
    );
    assert!(
        schedule_frame_retention(
            &sources,
            &parsed,
            captured,
            FrameRetention::Keyframe {
                policy_id: "new-grant-after-expiry".into(),
                keep_ms: 600000
            },
            |_, _| true
        )
        .is_err()
    );
    clock.store(captured + 600000, Ordering::Release);
    assert_eq!(sources.sweep_binary_expiry(captured + 600000).unwrap(), 1);
    assert!(
        blobs
            .inspect_orphans(&Default::default())
            .unwrap()
            .is_empty()
    );
    assert!(
        sources
            .image_bytes(&keyframe.source, &keyframe.use_scope)
            .is_err()
    );
    assert_eq!(
        sources
            .resolve(&witness, &ordinary.use_scope)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("预算")
    );
    assert_eq!(sources.sweep_binary_expiry(captured + 600000).unwrap(), 0);
}

#[test]
#[cfg(windows)]
fn failed_physical_frame_delete_stays_denied_and_restart_retries_the_ledger() {
    use crate::keyframes::*;
    use std::os::windows::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    let png = png_bytes(100, 80);
    let input = record(&png);
    let captured = input.time.captured_at.utc.timestamp_millis();
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(captured));
    let (db, sources, blobs) = retained_source_store(temp.path(), clock.clone());
    let source = sources.accept(input, &png).unwrap();
    schedule_frame_retention(
        &sources,
        &source,
        captured,
        FrameRetention::Ordinary,
        |_, _| true,
    )
    .unwrap();
    let path = blobs
        .inspect_orphans(&Default::default())
        .unwrap()
        .pop()
        .unwrap();
    // Actual Windows no-share-delete handle, not an injected fake failure.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(temp.path().join("blobs").join(path))
        .unwrap();
    clock.store(captured + 300000, Ordering::Release);
    assert!(sources.sweep_binary_expiry(captured + 300000).is_err());
    assert!(
        sources
            .image_bytes(&source.source, &source.use_scope)
            .is_err()
    );
    let state: String = db
        .read_view()
        .query(|c| c.query_row("SELECT status FROM ing_binary_deadlines", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(state, "purging");
    drop(sources);
    drop(db);
    drop(held);
    let (db, sources, blobs) = retained_source_store(temp.path(), clock);
    assert_eq!(sources.sweep_binary_expiry(captured + 300000).unwrap(), 1);
    assert!(
        blobs
            .inspect_orphans(&Default::default())
            .unwrap()
            .is_empty()
    );
    let pending: i64 = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM ing_binary_deadlines", [], |r| {
                r.get(0)
            })
        })
        .unwrap();
    assert_eq!(pending, 0);
    assert!(
        sources
            .image_bytes(&source.source, &source.use_scope)
            .is_err()
    );
}

#[test]
fn default_deadline_is_atomic_with_receipt_and_parse_completion_releases_only_ordinary_pixels() {
    use crate::keyframes::*;
    let temp = tempfile::tempdir().unwrap();
    let png = png_bytes(100, 80);
    let input = record(&png);
    let captured = input.time.captured_at.utc.timestamp_millis();
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(captured));
    let (db, sources, blobs) = retained_source_store(temp.path(), clock.clone());
    let received = sources.accept(input, &png).unwrap();
    let deadline: i64 = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT expires_ms FROM ing_binary_deadlines", [], |r| {
                r.get(0)
            })
        })
        .unwrap();
    assert_eq!(deadline, captured + 300000);
    let plan = RetentionPlan {
        source_revision: received.revision.clone(),
        policy: FrameRetention::Ordinary,
        expires_ms: deadline,
    };
    assert!(finish_frame_parse(&sources, &received, &plan, captured + 1, |_, _| true).is_err());
    let (parser, _, _) = stub(0);
    let doc = parser
        .parse(&received, &png, frame(100, 80), vec![], &gate())
        .unwrap();
    let parsed = publish_text(&sources, &received, &doc, &gate()).unwrap();
    clock.store(captured + 1000, Ordering::Release);
    finish_frame_parse(&sources, &parsed, &plan, captured + 1000, |_, _| true).unwrap();
    assert!(
        blobs
            .inspect_orphans(&Default::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        sources
            .view(&parsed.source, &parsed.use_scope)
            .unwrap()
            .units[0]
            .text,
        "预算 1200.50 元，周五交付 API v2。"
    );
    assert!(
        sources
            .image_bytes(&parsed.source, &parsed.use_scope)
            .is_err()
    );
    finish_frame_parse(&sources, &parsed, &plan, captured + 1000, |_, _| true).unwrap();
    let mut ephemeral = record(&png);
    ephemeral.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    ephemeral.purpose = ImportPurpose::ThisRun;
    let ephemeral = sources.accept(ephemeral, &png).unwrap();
    schedule_frame_retention(
        &sources,
        &ephemeral,
        captured,
        FrameRetention::Ordinary,
        |r, _| sources.current(&r.source, &r.use_scope).is_ok(),
    )
    .unwrap();
    assert!(
        schedule_frame_retention(
            &sources,
            &ephemeral,
            captured,
            FrameRetention::Keyframe {
                policy_id: "not-a-long-term-grant".into(),
                keep_ms: 600000
            },
            |_, _| true
        )
        .is_err()
    );
    clock.store(captured + 300000, Ordering::Release);
    assert_eq!(sources.sweep_binary_expiry(captured + 300000).unwrap(), 1);
    assert!(
        sources
            .image_bytes(&ephemeral.source, &ephemeral.use_scope)
            .is_err()
    );
    assert!(
        blobs
            .inspect_orphans(&Default::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "requires 50 actual isolated application captures and local OCR"]
fn actual_action_observations_keep_unknown_business_actions_and_physically_release_pixels() {
    use crate::keyframes::*;
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/screen/actions/manifest.json")).unwrap(),
    )
    .unwrap();
    let rows = manifest["cases"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let provider = Arc::new(LocalProvider::open(config_for_install(&root, python, "ocr")).unwrap());
    let parser = VisibleTextParser::new(provider.clone()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let captured = record(&[0]).time.captured_at.utc.timestamp_millis();
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(captured));
    let (_db, sources, blobs) = retained_source_store(temp.path(), clock.clone());
    let mut previous: std::collections::BTreeMap<String, ScreenTextDocument> = Default::default();
    let mut reports = vec![];
    for row in rows {
        let snapshot = &row["after"];
        let bytes = std::fs::read(root.join(snapshot["path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            snapshot["sha256"].as_str().unwrap()
        );
        let mut input = record(&bytes);
        input.provenance = Some(SourceProvenance {
            public_source_url: manifest["public_source"]["url"].as_str().map(String::from),
            license: Some("MIT/public-source derivative plus authored local actions".into()),
            original_time: OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            simulation_override: Some(input.time.occurred.clone()),
        });
        let received = sources.accept(input, &bytes).unwrap();
        let plan = schedule_frame_retention(
            &sources,
            &received,
            captured,
            FrameRetention::Ordinary,
            |_, _| true,
        )
        .unwrap();
        let width = snapshot["width"].as_u64().unwrap() as u32;
        let height = snapshot["height"].as_u64().unwrap() as u32;
        let mut frame = frame(width, height);
        frame.window = serde_json::from_value(snapshot["session"].clone()).unwrap();
        frame.viewport = serde_json::from_value(snapshot["viewport"].clone()).unwrap();
        frame.region = Some(match row["application"].as_str().unwrap() {
            "vscode" => PixelRect {
                left: 60,
                top: 85,
                width: 740.min(width - 60),
                height: 250.min(height - 85),
            },
            "writer" => PixelRect {
                left: 180,
                top: 240,
                width: 650.min(width - 180),
                height: 340.min(height - 240),
            },
            _ => PixelRect {
                left: 0,
                top: 40,
                width,
                height: 480.min(height - 40),
            },
        });
        let started = std::time::Instant::now();
        let doc = parser
            .parse(&received, &bytes, frame, vec![], &gate())
            .unwrap();
        assert!(!doc.blocks.is_empty());
        let parsed = publish_text(&sources, &received, &doc, &gate()).unwrap();
        let quote = EvidenceRef {
            source: parsed.source.clone(),
            source_revision: parsed.revision.clone(),
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::OcrLine { line_zero_based: 0 },
                start_char: 0,
                end_char: doc.blocks[0].text.chars().count().min(12) as u32,
            },
        };
        clock.store(captured + 1, Ordering::Release);
        finish_frame_parse(&sources, &parsed, &plan, captured + 1, |_, _| true).unwrap();
        assert!(
            blobs
                .inspect_orphans(&Default::default())
                .unwrap()
                .is_empty()
        );
        assert!(
            sources
                .image_bytes(&parsed.source, &parsed.use_scope)
                .is_err()
        );
        assert!(
            sources
                .resolve(&quote, &parsed.use_scope)
                .unwrap()
                .exact_text
                .is_some()
        );
        let app = row["application"].as_str().unwrap();
        let difference = previous.get(app).map(|old| compare_visible(old, &doc));
        assert!(
            difference
                .as_ref()
                .is_none_or(|d| !d.business_action_proven)
        );
        let observed = doc
            .blocks
            .iter()
            .map(|b| b.text.clone())
            .collect::<Vec<_>>()
            .join(" ");
        if row["action_truth"] == "submission_failed" {
            assert!(
                observed.contains("500"),
                "actual failure status missing in visible OCR: {observed}"
            );
        }
        reports.push(serde_json::json!({"id":row["id"],"application":app,"action_truth":row["action_truth"],"source":parsed.source,"image_sha256":doc.image_sha256,"blocks":doc.blocks.len(),"region":doc.parsed_region,"gaps":doc.gaps,"difference":difference,"seconds":started.elapsed().as_secs_f64(),"image_physically_removed":true,"exact_text_remains_readable":true,"business_action_proven":false}));
        previous.insert(app.into(), doc);
        println!("actual_action_case={}", row["id"]);
    }
    provider.unload();
    std::fs::write(root.join("artifacts/screen/actions/results.json"),serde_json::to_vec_pretty(&serde_json::json!({"model_identity":provider.model_identity(),"cases":reports,"limits":"50 real isolated application observations and real local OCR. Known disk hashes/HTTP500 logs are independent test oracles, not authority provided to the screen parser. Fresh explicit window selections differ between screenshots, so temporal comparisons stay incomparable; this does not validate continuous-window delta accuracy. No external human review claimed. Ordinary images physically removed after parse; independently authorized excerpts remain."})).unwrap()).unwrap();
}
