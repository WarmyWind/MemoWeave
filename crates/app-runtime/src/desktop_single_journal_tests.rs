//! Actual default Root, native parser and original bytes; no model inference.
use super::*;
use crate::native_import::SelectedImport;
use memoweave_ingestion::importers::ImportWorkerClient;
use sha2::{Digest, Sha256};

fn workspace() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap() }
fn parser() -> Arc<ImportWorkerClient> { Arc::new(ImportWorkerClient::open(&workspace(), std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into()).unwrap()) }
fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView { root.handle(&IpcRequest { schema_version: 1, request_id: RunId::new(), action }).unwrap() }
fn today(root: &DesktopRoot) -> String { let DesktopView::Status { status } = ask(root, DesktopAction::GetStatus {}) else { panic!("status") }; status.today }

#[test]
#[ignore = "actual Windows volume, isolated SQLCipher profile and native parser"]
fn exhausted_profile_budget_keeps_existing_readable_and_selected_imports_retryable() {
    use std::sync::atomic::Ordering;

    let dir = tempfile::tempdir().unwrap();
    let profile_dir = dir.path().join("profile");
    let inputs = dir.path().join("inputs");
    std::fs::create_dir(&inputs).unwrap();
    let batch_input = inputs.join("pending.md");
    let batch_text = b"Authored storage test: retain the approved estimate of 1200.50 yuan.";
    std::fs::write(&batch_input, batch_text).unwrap();
    let public = workspace().join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let public_bytes = std::fs::read(&public).unwrap();
    let root = DesktopRoot::open_with_import_runtime(&profile_dir, None, Some(parser())).unwrap();
    let epoch = || root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let request = |action| root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    });
    ask(&root, DesktopAction::SetMemorySettings { enabled: true, expected_policy: epoch() });
    let select = |path: &Path| root.stage_selected_import(SelectedImport::open(path).unwrap()).unwrap();
    let first = select(&public);
    let apply = |id, purpose| request(DesktopAction::AdoptImportFile { id, purpose, expected_policy: epoch() });
    let DesktopView::ImportAdopted { adoption: known } = apply(first.id, ImportUse::Background).unwrap() else {
        panic!("original import receipt");
    };
    let retained = select(&batch_input);
    let frozen = crate::native_batch::FrozenBatch::from_directory(&inputs).unwrap();
    let batch = root.stage_selected_batch(frozen).unwrap();
    let apply_batch = || request(DesktopAction::AdoptImportBatch {
        batch: batch.id,
        purpose: ImportUse::Background,
        expected_policy: epoch(),
    });
    let capacity = &root.profile.storage_budget_bytes;
    let prior_policy = epoch();
    capacity.store(1 << 20, Ordering::Release);
    let blocked_at = std::time::Instant::now();
    for denied in [apply(retained.id, ImportUse::Background), apply_batch()] {
        assert_eq!(denied.unwrap_err().code, "profile_budget_reached");
    }
    let blocked_ms = blocked_at.elapsed().as_millis();
    assert_eq!(epoch(), prior_policy);
    assert_eq!(root.imports.batches().unwrap().len(), 1);
    assert_eq!(root.profile.storage().read_view().query(|db| {
        db.query_row("SELECT count(*) FROM ing_sources", [], |r| r.get::<_, i64>(0))
    }).unwrap(), 1);
    assert_eq!(root.imports.staging().selected_bytes(retained.id).unwrap(), batch_text.len() as u64);
    assert_eq!(root.batch_staging.preview(batch.id).unwrap().files.len(), 1);
    assert!(root.search_work_text("FancyZones").unwrap().hits.iter()
        .any(|hit| hit.reference.source == known.source));

    let temporary = select(&batch_input);
    let DesktopView::ImportAdopted { adoption } = apply(temporary.id, ImportUse::ThisQuestion).unwrap() else {
        panic!("temporary import receipt");
    };
    assert!(adoption.temporary_run.is_some());
    ask(&root, DesktopAction::CloseTemporaryImport { id: adoption.id });
    capacity.store(crate::profile_capacity::PROFILE_BUDGET_BYTES, Ordering::Release);
    let DesktopView::ImportAdopted { adoption: retried } = apply(retained.id, ImportUse::Background).unwrap() else {
        panic!("retried single import receipt");
    };
    apply_batch().unwrap();
    let batch_source = root.imports.batch(batch.id).unwrap().items[0].source.clone();
    assert_eq!(std::fs::read(&batch_input).unwrap(), batch_text);
    drop(root);

    let root = DesktopRoot::open(&profile_dir, None).unwrap();
    for (source, expected) in [
        (&known.source, public_bytes.as_slice()),
        (&retried.source, batch_text.as_slice()),
        (&batch_source, batch_text.as_slice()),
    ] {
        assert_eq!(root.modules.sources.display_raw_bytes(source, &UseScope::LongTerm).unwrap(), expected);
    }
    println!("PROFILE_DISK_ADMISSION actual_ntfs_sqlcipher=true profile_budget_denials=2 denial_pair_ms={blocked_ms} new_persistent_sources_while_blocked=0 import_policy_unchanged=true temporary_import_allowed=true retried_identical_selections=2 cold_original_bytes_verified=3");
}

#[test]
#[ignore = "actual AppContainer parser and public original; native single-file Background/Template/R1 history and cold reopen"]
fn actual_single_file_adoptions_share_durable_history_and_temporary_inputs_never_join_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = workspace().join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(parser())).unwrap();
    let epoch = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(&root, DesktopAction::SetMemorySettings { enabled: true, expected_policy: epoch });
    let mut originals = vec![];
    for purpose in [ImportUse::Background, ImportUse::Template] {
        let selection = root.stage_selected_import(SelectedImport::open(&file).unwrap()).unwrap();
        let epoch = root.profile.policy().cache_stamp().unwrap().epochs.policy;
        let DesktopView::ImportAdopted { adoption } = ask(&root, DesktopAction::AdoptImportFile { id: selection.id, purpose, expected_policy: epoch }) else { panic!("adoption") };
        let batch = root.imports.batch(selection.id).unwrap();
        assert!(!batch.receipt_recovered);
        assert_eq!(batch.items[0].source, adoption.source);
        assert_eq!(batch.items[0].result.as_ref().unwrap().revision, adoption.revision);
        assert_eq!(root.modules.sources.display_raw_bytes(&adoption.source, &UseScope::LongTerm).unwrap(), std::fs::read(&file).unwrap());
        originals.push((adoption.source, adoption.revision));
    }
    let selection = root.stage_selected_import(SelectedImport::open(&file).unwrap()).unwrap();
    let epoch = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::ImportAdopted { adoption } = ask(&root, DesktopAction::AdoptImportFile { id: selection.id, purpose: ImportUse::ThisQuestion, expected_policy: epoch }) else { panic!("R1") };
    assert!(adoption.temporary_run.is_some());
    assert!(!root.imports.has_batch(selection.id).unwrap());
    ask(&root, DesktopAction::CloseTemporaryImport { id: adoption.id });
    assert_eq!(root.imports.batches().unwrap().len(), 2);
    let DesktopView::Timeline { items, .. } = ask(&root, DesktopAction::TimelinePage { date: today(&root), cursor: None }) else { panic!("timeline") };
    assert_eq!(items.len(), 2);
    let ids = items.iter().map(|i| i.id).collect::<Vec<_>>();
    drop(root);
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(parser())).unwrap();
    let DesktopView::Timeline { items, .. } = ask(&root, DesktopAction::TimelinePage { date: today(&root), cursor: None }) else { panic!("timeline") };
    assert_eq!(items.iter().map(|i| i.id).collect::<Vec<_>>(), ids);
    assert_eq!(root.imports.batches().unwrap().len(), 2);
    for (source, revision) in originals {
        assert_eq!(root.modules.sources.current(&source, &UseScope::LongTerm).unwrap().revision, revision);
        assert_eq!(root.modules.sources.display_raw_bytes(&source, &UseScope::LongTerm).unwrap(), std::fs::read(&file).unwrap());
    }
}

#[test]
#[ignore = "existing real onboarding failure profile; recover its original receipt, verify actual original SHA and reopen with no reparse"]
fn actual_legacy_onboarding_original_recovers_history_without_reimporting_or_changing_source() {
    let directory = workspace().join(".local/onboarding-native-494880fe-bb50-4f0a-8896-1b9b02b7cf5e/profile");
    assert!(directory.is_dir(), "Run the preserved original onboarding case first");
    let mut expected = None;
    for _ in 0..2 {
        let root = DesktopRoot::open_with_import_runtime(&directory, None, Some(parser())).unwrap();
        let batches = root.imports.batches().unwrap();
        assert_eq!(batches.len(), 1);
        let batch = root.imports.batch(batches[0].id).unwrap();
        assert!(batch.receipt_recovered);
        assert_eq!(batch.items.len(), 1);
        let source = &batch.items[0].source;
        let record = root.modules.sources.current(source, &UseScope::LongTerm).unwrap();
        let raw = root.modules.sources.display_raw_bytes(source, &UseScope::LongTerm).unwrap();
        let hash = format!("{:x}", Sha256::digest(&raw));
        assert_eq!(hash, "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3");
        assert!(matches!(record.time.occurred, OccurrenceTime::Unknown { .. }));
        assert_eq!(record.revision.number, 2);
        assert!(batch.items[0].result.is_none());
        let state = serde_json::json!({"batch":batch,"source":record,"raw_sha256":hash,"bytes":raw.len()});
        if let Some(prior) = &expected { assert_eq!(prior, &state); } else { expected = Some(state); }
        let date = record.time.recorded_at.utc.with_timezone(&chrono_tz::Asia::Shanghai).format("%Y-%m-%d").to_string();
        let DesktopView::Timeline { items, .. } = ask(&root, DesktopAction::TimelinePage { date, cursor: None }) else { panic!("timeline") };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "恢复资料接收回执");
    }
    let out = workspace().join("artifacts/desktop/onboarding-repair");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("recovered-originals.json"), serde_json::to_vec_pretty(&serde_json::json!({"actual_default_Root":true,"actual_original_verified":expected,"cold_reopens":2,"model_calls":0,"reimports":0,"source_revision_preserved":true,"MVP_complete":false})).unwrap()).unwrap();
}
