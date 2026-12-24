#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::importers::ImportWorkerClient;
use std::{sync::Arc, time::Instant};
fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        },
    )
}
#[test]
fn local_text_search_does_not_bypass_disabled_memory() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(root.search_work_text("公开规格").is_err());
}

#[test]
#[ignore = "actual public file parser with an occupied SQLCipher work queue"]
fn a_submitted_import_keeps_its_source_while_waiting_for_queue_capacity() {
    use memoweave_ingestion::batch_jobs::BatchItemState;
    use memoweave_job_runtime::{JobRuntime, JobSpec, Priority, RetryMode};
    use std::{path::Path, thread, time::Duration};
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into();
    let client = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    let policy = || root.profile().policy().cache_stamp().unwrap().epochs;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy().policy,
        },
    )
    .unwrap();

    let store = root.profile().storage();
    let occupier = Arc::new(
        JobRuntime::new(
            store.module_writer("STO").unwrap(),
            store.read_view(),
            2,
            60_000,
        )
        .unwrap(),
    );
    let wall = || chrono::Utc::now().timestamp_millis();
    let hold_slot = |sequence| {
        let id = occupier
            .enqueue(
                JobSpec {
                    schema_version: 1,
                    kind: "fixture.occupy".into(),
                    source: SourceRef {
                        device_id: root.profile().identity().device,
                        stream_id: StreamId::new(),
                        sequence,
                    },
                    input_revision: RevisionRef {
                        entity_id: EntityId::new(),
                        revision_id: RevisionId::new(),
                        number: 1,
                    },
                    epochs: policy(),
                    model_identity: "fixture".into(),
                    scope_fingerprint: "0".repeat(64),
                    input_hash: "1".repeat(64),
                    max_retries: 0,
                    retry_mode: RetryMode::Never,
                },
                Priority::Interactive,
                wall(),
            )
            .unwrap();
        occupier.claim_job(id, wall(), |_| true).unwrap().unwrap()
    };
    let leases = [hold_slot(1), hold_slot(2)];
    let fixture = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let staged = root
        .stage_selected_import(SelectedImport::open(&fixture).unwrap())
        .unwrap();
    let reader = store.read_view();
    let start = Instant::now();
    let (adopted, queued_ms) = thread::scope(|scope| {
        let release = scope.spawn(|| {
            let queued = loop {
                let pending = reader.query(|db| db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sto_jobs WHERE state='pending' AND json_extract(spec_json,'$.kind')='ing.import')",
                    [], |row| row.get::<_, bool>(0),
                )).unwrap();
                if pending {break start.elapsed().as_millis();}
                assert!(start.elapsed() < Duration::from_millis(1500));
                thread::sleep(Duration::from_millis(10));
            };
            thread::sleep(Duration::from_millis(120));
            occupier.complete(&leases[0], serde_json::json!({"fixture":"released"}), wall(), |_| true).unwrap();
            queued
        });
        let adopted = ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: staged.id,
                purpose: ImportUse::Background,
                expected_policy: policy().policy,
            },
        );
        (adopted, release.join().unwrap())
    });
    let DesktopView::ImportAdopted { adoption } = adopted.unwrap() else {
        panic!("actual import receipt")
    };
    assert!(
        adoption.units > 0
            && root
                .search_work_text("FancyZones")
                .unwrap()
                .hits
                .iter()
                .any(|hit| hit.reference.source == adoption.source)
    );
    let imported = reader.query(|db| db.query_row(
        "SELECT count(*) FROM sto_jobs WHERE json_extract(spec_json,'$.kind')='ing.import' AND state='succeeded'",
        [], |row| row.get::<_, i64>(0),
    )).unwrap();
    assert_eq!(imported, 1);
    let first_completed_ms = start.elapsed().as_millis();

    let third = hold_slot(3);
    let other = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/settings-search.md");
    let staged = root
        .stage_selected_import(SelectedImport::open(&other).unwrap())
        .unwrap();
    let batch_status = || {
        let DesktopView::ImportBatchProgress { batch } = ask(
            &root,
            DesktopAction::GetImportBatchProgress { batch: staged.id },
        )
        .unwrap() else {
            panic!("actual durable batch")
        };
        batch
    };
    let timeout_at = Instant::now();
    let busy = ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: staged.id,
            purpose: ImportUse::Background,
            expected_policy: policy().policy,
        },
    );
    let expired = timeout_at.elapsed();
    assert!(matches!(busy, Err(error) if error.code == "import_processing_capacity"));
    assert!(expired >= Duration::from_secs(2));
    let waiting = batch_status();
    assert_eq!(waiting.items[0].state, BatchItemState::Failed);
    let original_source = waiting.items[0].source.clone();
    assert_ne!(original_source, adoption.source);

    occupier.cancel(third.job_id).unwrap();
    occupier.acknowledge_cancel(&third).unwrap();
    occupier.cancel(leases[1].job_id).unwrap();
    occupier.acknowledge_cancel(&leases[1]).unwrap();
    ask(&root, DesktopAction::RetryImportBatch { batch: staged.id }).unwrap();
    let retry_at = Instant::now();
    loop {
        let current = batch_status();
        let item = &current.items[0];
        assert_eq!(item.source, original_source);
        if item.state == BatchItemState::Parsed {
            assert!(item.result.as_ref().is_some_and(|result| result.units > 0));
            break;
        }
        assert!(retry_at.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(40));
    }
    println!(
        "public import queued_ms={queued_ms} completed_ms={first_completed_ms} capacity_timeout_ms={} same_source_retry_ms={}",
        expired.as_millis(),
        retry_at.elapsed().as_millis()
    );
}

#[test]
#[ignore = "actual pinned public work document parser, default Root FTS and source deletion"]
fn actual_default_import_is_source_indexed_searchable_after_cold_open_and_deleted_without_reviving()
{
    use sha2::{Digest, Sha256};
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    let epoch = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch,
        },
    )
    .unwrap();
    let relative = "microsoft-PowerToys/doc/specs/FancyZones-DCR.md";
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let asset = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["relative_path"] == relative)
        .unwrap();
    let path = workspace.join("data/public/raw").join(relative);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        asset["sha256"].as_str().unwrap()
    );
    let selected = root
        .stage_selected_import(SelectedImport::open(&path).unwrap())
        .unwrap();
    let start = Instant::now();
    let DesktopView::ImportAdopted { adoption } = ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: selected.id,
            purpose: ImportUse::Background,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap() else {
        panic!()
    };
    let adoption_ms = start.elapsed().as_secs_f64() * 1000.;
    let start = Instant::now();
    let result = root.search_work_text("FancyZones").unwrap();
    let query_ms = start.elapsed().as_secs_f64() * 1000.;
    assert!(
        result
            .hits
            .iter()
            .any(|h| h.reference.source == adoption.source && h.exact_text.contains("FancyZones")),
        "real source not indexed: {:?}",
        result.gaps
    );
    let count = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row("SELECT COUNT(*) FROM ret_search_documents", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert!(count > 0);
    let source = adoption.source;
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(
        cold.search_work_text("FancyZones")
            .unwrap()
            .hits
            .iter()
            .any(|h| h.reference.source == source)
    );
    let epoch = cold.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &cold,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: epoch,
        },
    )
    .unwrap();
    assert!(cold.search_work_text("FancyZones").is_err());
    let epoch = cold.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &cold,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch,
        },
    )
    .unwrap();
    assert!(
        cold.search_work_text("FancyZones")
            .unwrap()
            .hits
            .iter()
            .any(|h| h.reference.source == source)
    );
    assert!(cold.delete_source(&source).unwrap().local_complete);
    assert!(cold.search_work_text("FancyZones").unwrap().hits.is_empty());
    let after = cold
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row("SELECT COUNT(*) FROM ret_search_documents", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(after, 0);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    let evidence = serde_json::json!({"actual_default_root":true,"actual_public_document":true,"input_sha256":asset["sha256"],"actual_fts_documents":count,"adoption_sample_ms":adoption_ms,"search_sample_ms":query_ms,"cold_reopen_searchable":true,"memory_off_denied":true,"deleted_projection_rows":after,"original_unchanged":true,"agent_background_wiring_complete":false,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/retrieval")).unwrap();
    std::fs::write(
        workspace.join("artifacts/retrieval/default-import-index.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    println!(
        "DEFAULT_IMPORT_INDEX documents={count} actual_fts=true cold_reopen=true deleted_rows={after} query_ms={query_ms:.3}"
    );
}
