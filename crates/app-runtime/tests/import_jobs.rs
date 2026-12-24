//! Real SQLCipher/STO leases/ING. Ordinary parsed bodies and policy/time are
//! authored controls; the ignored case invokes the actual parser and local OCR.
use memoweave_app_runtime::import_jobs::*;
use memoweave_domain::*;
use memoweave_ingestion::{import_intent::*, importers::*, *};
use memoweave_job_runtime::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::{BlobStore, ProfileKey, Storage};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    },
};
#[path = "cases/owned_import.rs"]
mod owned_import;
struct Setup {
    _temp: tempfile::TempDir,
    db: Storage,
    sources: Arc<SourceStore>,
    jobs: Arc<JobRuntime>,
    policy: Arc<AtomicU64>,
    clock: Arc<AtomicI64>,
}
impl Setup {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([209; 16]), [211; 32]);
        let db = Storage::open(
            temp.path().join("main.db"),
            key.database_key().unwrap(),
            &memoweave_app_runtime::schema::registry().unwrap(),
        )
        .unwrap();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
            Arc::new(|_, _| true),
        ));
        let jobs = Arc::new(
            JobRuntime::new(db.module_writer("STO").unwrap(), db.read_view(), 2, 60000).unwrap(),
        );
        Self {
            _temp: temp,
            db,
            sources,
            jobs,
            policy: Arc::new(AtomicU64::new(2)),
            clock: Arc::new(AtomicI64::new(1000)),
        }
    }
    fn source(&self, raw: &[u8], kind: SourceKind, mime: &str) -> SourceRecord {
        let now = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let channel = match kind {
            SourceKind::ImportedImage => Channel::ImportedImage,
            SourceKind::ImportedAudio => Channel::ImportedAudio,
            _ => Channel::File,
        };
        let record = SourceRecord {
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
            kind,
            resource: Resource {
                channel,
                id: "explicit-current-import-job-contract".into(),
            },
            display_name: "explicit test input".into(),
            mime_type: mime.into(),
            content_sha256: format!("{:x}", Sha256::digest(raw)),
            content_bytes: raw.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Unknown {
                    reason: UnknownTimeReason::NotProvided,
                },
                captured_at: now.clone(),
                received_at: now.clone(),
                recorded_at: now,
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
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
        self.sources.accept(record, raw).unwrap()
    }
    fn lease(&self, source: &SourceRecord, policy: u64, parser: &str) -> Lease {
        let epochs = Epochs {
            policy,
            deletion: 1,
        };
        let scope_fingerprint = import_scope_fingerprint(&source.use_scope, &epochs);
        self.jobs
            .enqueue(
                JobSpec {
                    schema_version: 1,
                    kind: "ing.import".into(),
                    source: source.source.clone(),
                    input_revision: source.revision.clone(),
                    epochs,
                    model_identity: parser.into(),
                    scope_fingerprint,
                    input_hash: source.content_sha256.clone(),
                    max_retries: 0,
                    retry_mode: RetryMode::Never,
                },
                Priority::Interactive,
                self.clock.load(Ordering::Acquire),
            )
            .unwrap();
        self.jobs
            .claim(self.clock.load(Ordering::Acquire), |_| true)
            .unwrap()
            .unwrap()
    }
    fn bind(&self, lease: Lease, parser: &str) -> Result<BoundImportJob, ImportError> {
        let policy = self.policy.clone();
        let clock = self.clock.clone();
        bind_import_job(
            self.sources.clone(),
            self.jobs.clone(),
            lease,
            UseScope::LongTerm,
            Arc::new(move |i| {
                i.processing_epochs.policy == policy.load(Ordering::Acquire)
                    && i.processing_epochs.deletion == 1
            }),
            Arc::new(move || clock.load(Ordering::Acquire)),
            parser,
        )
    }
}
fn parsed(job: &BoundImportJob, text: &str) -> ImportResult {
    let i = job.input();
    ImportResult {
        source: i.source.source.clone(),
        input_revision: i.source.revision.clone(),
        epochs: i.processing_epochs.clone(),
        use_scope: i.source.use_scope.clone(),
        content_sha256: i.source.content_sha256.clone(),
        operation_id: i.job,
        parser_version: i.parser_identity.clone(),
        units: vec![ParsedUnit {
            unit: DocumentUnit::Text,
            text: text.into(),
            audio_range: None,
        }],
        gaps: vec![],
        gap_reasons: vec![],
        audio_layout: None,
        image_layout: None,
        metadata: serde_json::json!({"authored_contract_body":true}),
        pcm: zeroize::Zeroizing::new(vec![]),
        processing_ms: 0,
    }
}
#[test]
fn actual_current_lease_can_process_old_capture_without_rewriting_its_epochs_time_or_purpose() {
    let s = Setup::new();
    let original = s.source(
        b"authored old capture",
        SourceKind::ImportedDocument,
        "text/plain",
    );
    let old = s.lease(&original, 1, "authored-parser");
    assert!(s.bind(old.clone(), "authored-parser").is_err());
    s.jobs.cancel(old.job_id).unwrap();
    s.jobs.acknowledge_cancel(&old).unwrap();
    let lease = s.lease(&original, 2, "authored-parser");
    let job = s.bind(lease.clone(), "authored-parser").unwrap();
    let output = parsed(&job, "authored parser output");
    let legacy_gate: ImportCommitGate = Arc::new(|_, _| true);
    assert!(publish_import(&s.sources, &original, &output, &legacy_gate).is_err());
    let published = job.publish(&s.sources, &output).unwrap();
    assert_eq!(published.epochs, original.epochs);
    assert_eq!(published.time, original.time);
    assert_eq!(published.purpose, original.purpose);
    assert_eq!(published.revision.number, 2);
    assert_eq!(published.processing, ProcessingState::MemoryPending);
    let recorded=s.db.read_view().query(|db|db.query_row("SELECT policy_epoch FROM sto_commands WHERE owner='ING' AND command_key LIKE 'ing:parse:%' ORDER BY memory_seq DESC LIMIT 1",[],|r|r.get::<_,i64>(0))).unwrap();
    assert_eq!(recorded, 2);
    let policy = s.policy.clone();
    let router = ImportIntentRouter::new(
        s.sources.clone(),
        Arc::new(move |r| r.epochs.policy == policy.load(Ordering::Acquire)),
    );
    let request = ImportIntentRequest {
        primary: EvidenceRef {
            source: published.source.clone(),
            source_revision: published.revision.clone(),
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: "authored parser output".chars().count() as u32,
            },
        },
        prior: None,
        use_scope: UseScope::LongTerm,
        epochs: Epochs {
            policy: 2,
            deletion: 1,
        },
    };
    let prepared = router.prepare(request).unwrap();
    assert_eq!(prepared.source().epochs.policy, 1);
    s.policy.store(3, Ordering::Release);
    assert!(router.revalidate(&prepared).is_err());
    assert!(
        s.sources
            .processing_receipt(&published.source, &UseScope::LongTerm)
            .is_err()
    );
}
#[test]
fn tampered_or_cancelled_stored_lease_and_late_result_cannot_be_refreshed_into_a_new_job() {
    let s = Setup::new();
    let source = s.source(
        b"authored job source",
        SourceKind::ImportedDocument,
        "text/plain",
    );
    let old = s.lease(&source, 1, "authored-parser");
    let mut forged = old.clone();
    forged.spec.epochs.policy = 2;
    forged.spec.scope_fingerprint =
        import_scope_fingerprint(&UseScope::LongTerm, &forged.spec.epochs);
    assert!(s.bind(forged, "authored-parser").is_err());
    s.jobs.cancel(old.job_id).unwrap();
    s.jobs.acknowledge_cancel(&old).unwrap();
    let lease = s.lease(&source, 2, "authored-parser");
    let job = s.bind(lease.clone(), "authored-parser").unwrap();
    let output = parsed(&job, "authored stale output");
    s.jobs.cancel(lease.job_id).unwrap();
    assert!(!job.is_live());
    assert!(job.publish(&s.sources, &output).is_err());
    s.jobs.acknowledge_cancel(&lease).unwrap();
    assert_eq!(
        s.sources
            .current(&source.source, &UseScope::LongTerm)
            .unwrap()
            .revision,
        source.revision
    );
    s.policy.store(3, Ordering::Release);
    let next = s.lease(&source, 3, "authored-parser");
    let fresh = s.bind(next, "authored-parser").unwrap();
    assert!(fresh.publish(&s.sources, &output).is_err());
    let output = parsed(&fresh, "authored fresh output");
    s.policy.store(4, Ordering::Release);
    assert!(fresh.publish(&s.sources, &output).is_err());
    assert_eq!(
        s.sources
            .current(&source.source, &UseScope::LongTerm)
            .unwrap()
            .revision,
        source.revision
    );
}
#[test]
#[ignore = "actual pinned AppContainer parser and local OCR with public document/image bytes"]
fn actual_public_document_and_local_ocr_use_current_jobs_with_original_capture_epochs() {
    use memoweave_domain::ports::*;
    use memoweave_lifecycle::participants::{DerivedType, ParticipantRegistry};
    use memoweave_model_gateway::{LocalProvider, ModelProvider, config_for_install};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let started = std::time::Instant::now();
    let client = ImportWorkerClient::open(&root, python.clone()).unwrap();
    let ocr = LocalProvider::open(config_for_install(&root, python, "ocr")).unwrap();
    let cold_ms = started.elapsed().as_secs_f64() * 1000.0;
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let doc = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "document")
        .unwrap();
    let raw = std::fs::read(
        root.join("data/public/raw")
            .join(doc["relative_path"].as_str().unwrap()),
    )
    .unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&raw)), doc["sha256"]);
    let matrix: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/import/fixtures.json")).unwrap(),
    )
    .unwrap();
    let image = matrix["samples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "actual_public_screen_png")
        .unwrap();
    let pixels = std::fs::read(root.join(image["path"].as_str().unwrap())).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&pixels)), image["sha256"]);
    let s = Setup::new();
    let mut rows = Vec::new();
    for (raw, format, mime, label) in [
        (
            &raw,
            ImportFormat::Markdown,
            "text/markdown",
            "public-powertoys-document",
        ),
        (
            &pixels,
            ImportFormat::Png,
            "image/png",
            "previously-captured-public-work-screen",
        ),
    ] {
        let source = s.source(raw, format.source_kind(), mime);
        let lease = s.lease(&source, 2, client.identity());
        let job = s.bind(lease.clone(), client.identity()).unwrap();
        let calls = AtomicU64::new(0);
        let at = std::time::Instant::now();
        let mut parsed = job
            .parse_monitored(&client, raw, format, &AtomicBool::new(false), &|_| {
                calls.fetch_add(1, Ordering::Relaxed);
            })
            .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(parsed.epochs.policy, 2);
        assert_eq!(source.epochs.policy, 1);
        if format == ImportFormat::Png {
            job.enrich_image(&ocr, raw, &mut parsed, &AtomicBool::new(false))
                .unwrap();
            assert!(!parsed.units.is_empty());
            assert!(parsed.units.iter().any(|u| {
                u.text
                    .contains(image["truth"]["contains"].as_str().unwrap())
            }));
        }
        let published = job.publish(&s.sources, &parsed).unwrap();
        assert_eq!(published.epochs, source.epochs);
        assert_eq!(published.time, source.time);
        assert_eq!(published.revision.number, 2);
        assert_eq!(published.processing, ProcessingState::MemoryPending);
        s.jobs
            .complete(
                &lease,
                serde_json::json!({"source_revision":published.revision}),
                s.clock.load(Ordering::Acquire),
                |spec| spec.epochs.policy == s.policy.load(Ordering::Acquire),
            )
            .unwrap();
        let initial_parse_ms = at.elapsed().as_secs_f64() * 1000.0;
        let reparse = if format == ImportFormat::Markdown {
            let policy = s.policy.clone();
            let port = Arc::new(SourceLifecyclePort::new(
                s.sources.clone(),
                Arc::new(move |c| c.scope.epochs.policy == policy.load(Ordering::Acquire)),
            ));
            let mut registry = ParticipantRegistry::default();
            registry.register(port.clone()).unwrap();
            registry
                .enable_persistent_type(DerivedType {
                    name: "source.records".into(),
                    owner: "ING",
                    includes_original_binary: true,
                })
                .unwrap();
            let command = LifecycleCommand {
                operation_id: RunId::new(),
                action: LifecycleAction::Reindex,
                scope: AccessScope {
                    grant_id: GrantId::new(),
                    epochs: Epochs {
                        policy: 2,
                        deletion: 1,
                    },
                    allowed_sources: vec![published.source.clone()],
                    purpose: "actual-retained-source-reassessment".into(),
                },
                targets: vec![published.source.clone()],
                artifacts: LifecycleArtifacts::AllArtifacts,
            };
            assert!(port.apply(&command).unwrap().complete);
            assert_eq!(
                s.sources
                    .current(&published.source, &UseScope::LongTerm)
                    .unwrap()
                    .revision,
                published.revision
            );
            let lease = s.lease(&published, 2, client.identity());
            let job = s.bind(lease.clone(), client.identity()).unwrap();
            let at = std::time::Instant::now();
            let again = job
                .parse(&client, raw, format, &AtomicBool::new(false))
                .unwrap();
            let fresh = job.publish(&s.sources, &again).unwrap();
            assert_eq!(fresh.revision.number, 3);
            assert_eq!(fresh.epochs, source.epochs);
            assert_eq!(fresh.time, source.time);
            assert_eq!(fresh.processing, ProcessingState::MemoryPending);
            s.jobs
                .complete(
                    &lease,
                    serde_json::json!({"source_revision":fresh.revision}),
                    s.clock.load(Ordering::Acquire),
                    |_| s.policy.load(Ordering::Acquire) == 2,
                )
                .unwrap();
            Some(
                serde_json::json!({"source_lifecycle_port_v2_registered":true,"metadata_reassessment_kept_revision":2,"actual_parser_new_revision":fresh.revision,"reparse_and_publish_ms":at.elapsed().as_secs_f64()*1000.0,"capture_epochs_unchanged":true,"semantic_adoption":"pending"}),
            )
        } else {
            None
        };
        rows.push(serde_json::json!({"label":label,"raw_sha256":source.content_sha256,"captured_policy_epoch":1,"processing_policy_epoch":2,"native_worker_ready":true,"representation_revision":published.revision,"units":parsed.units.len(),"parse_and_publish_ms":initial_parse_ms,"semantic_adoption":"pending","original_time_unchanged":true,"reparse":reparse}));
    }
    let revoked_source = s.source(&raw, SourceKind::ImportedDocument, "text/markdown");
    let lease = s.lease(&revoked_source, 2, client.identity());
    let job = s.bind(lease.clone(), client.identity()).unwrap();
    let at_ready = std::sync::Mutex::new(None::<std::time::Instant>);
    let result = job.parse_monitored(
        &client,
        &raw,
        ImportFormat::Markdown,
        &AtomicBool::new(false),
        &|_| {
            *at_ready.lock().unwrap() = Some(std::time::Instant::now());
            s.policy.store(3, Ordering::Release);
        },
    );
    assert!(matches!(result, Err(ImportError::Revoked)));
    let revoked_return_ms = at_ready
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .elapsed()
        .as_secs_f64()
        * 1000.0;
    assert_eq!(
        s.sources
            .current(&revoked_source.source, &UseScope::LongTerm)
            .unwrap()
            .revision,
        revoked_source.revision
    );
    s.jobs.cancel(lease.job_id).unwrap();
    s.jobs.acknowledge_cancel(&lease).unwrap();
    let output = root.join("artifacts/import/current-job-progress.json");
    std::fs::write(output,serde_json::to_vec_pretty(&serde_json::json!({"actual_parser":true,"actual_appcontainer":true,"actual_local_ocr":true,"parser_identity":client.identity(),"ocr_identity":ocr.model_identity(),"cold_verify_ms":cold_ms,"lease_clock":"authored fixed clock; expiry and cancellation separately tested","public_document_id":doc["id"],"image_fixture_id":image["id"],"rows":rows,"revoked_after_native_worker_ready":{"old_revision_preserved":true,"return_after_owned_child_wait_ms":revoked_return_ms,"inference_or_semantic_adoption":false}})).unwrap()).unwrap();
    ocr.unload();
    println!(
        "ROOT_IMPORT_JOB actual_sqlcipher_leases_appcontainer_parser_local_ocr=true cases=2 capture_epochs_unchanged=true current_job_epoch=2 semantic_adoption=pending"
    );
}
