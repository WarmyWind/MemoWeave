#![cfg(windows)]
//! Real WPS exports through the production Root/AppContainer parser.
//! Authored body only; no personal package properties enter this evidence.
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_batch::FrozenBatch};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{
    batch_jobs::*, document_version_rules::*, document_versions::VersionSnapshot,
    importers::ImportWorkerClient,
};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const COMMON: &str = "Explicitly authored MemoWeave validation, not a user work fact. The lighthouse project budget requires checking original receipts, preserving review records, documenting unresolved questions and obtaining the responsible person confirmation before a submission. Saving this document does not prove work completion or final adoption.";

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
fn versions(root: &DesktopRoot, sources: Vec<SourceRef>) -> VersionSnapshot {
    let DesktopView::DocumentVersions { snapshot } =
        ask(root, DesktopAction::GetDocumentVersions { sources }).unwrap()
    else {
        panic!("wrong version view")
    };
    snapshot
}

#[test]
#[ignore = "requires the actual local WPS exports and pinned AppContainer parser"]
fn actual_wps_documents_keep_current_bodies_and_unknown_history_after_cold_restart() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let exported = workspace.join("artifacts/import/office-versions-v3");
    let exported_json = std::fs::read(exported.join("export.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        exported_json
            .strip_prefix(&[0xef, 0xbb, 0xbf])
            .unwrap_or(&exported_json),
    )
    .unwrap();
    assert_eq!(manifest["product_name"], "WPS Office");
    assert_eq!(manifest["actual_local_com_export"], true);
    assert_eq!(manifest["existing_document_contents_read"], false);
    assert_eq!(manifest["files"].as_array().unwrap().len(), 5);
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("input");
    std::fs::create_dir_all(input.join("other")).unwrap();
    for (index, day) in [15, 2, 11, 1, 7].into_iter().enumerate() {
        let name = format!("wps-budget-v{}.docx", index + 1);
        let original = std::fs::read(exported.join(&name)).unwrap();
        let hash = format!("{:x}", Sha256::digest(&original));
        let item = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap();
        assert_eq!(item["sha256"], hash);
        let target = input.join(&name);
        std::fs::write(&target, original).unwrap();
        std::fs::File::options()
            .write(true)
            .open(target)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_762_000_000 + day * 86400))
            .unwrap();
    }
    std::fs::copy(input.join("wps-budget-v3.docx"), input.join("z-copy.docx")).unwrap();
    std::fs::copy(
        workspace.join("artifacts/import/fixtures/docx_chinese.docx"),
        input.join("other/wps-budget-v1.docx"),
    )
    .unwrap();
    let client = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let profile = temporary.path().join("profile");
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client.clone())).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    let preview = root
        .stage_selected_batch(FrozenBatch::from_directory(&input).unwrap())
        .unwrap();
    assert_eq!(preview.candidate_files, 7);
    assert_eq!(preview.duplicate_files, 1);
    assert_eq!(preview.files.len(), 6);
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: preview.id,
            purpose: ImportUse::Background,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    let started = Instant::now();
    let done = loop {
        let DesktopView::ImportBatchProgress { batch } = ask(
            &root,
            DesktopAction::GetImportBatchProgress { batch: preview.id },
        )
        .unwrap() else {
            panic!("wrong import view")
        };
        if batch.items.len() == 6
            && batch
                .items
                .iter()
                .all(|i| i.state == BatchItemState::Parsed)
        {
            break batch;
        }
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "WPS import did not finish"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let import_ms = started.elapsed().as_secs_f64() * 1000.;
    let mut bodies = vec![];
    let mut family_sources = vec![];
    for version in 1..=5 {
        let name = format!("wps-budget-v{version}.docx");
        let item = done
            .items
            .iter()
            .find(|i| i.metadata.as_ref().unwrap().name == name)
            .unwrap();
        let (record, view) = root.imported_source(&item.source).unwrap();
        let body = view
            .units
            .iter()
            .map(|u| u.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let expected = format!("{COMMON}\nProposed ceiling: {}.00 yuan.", version * 100);
        assert_eq!(body.trim(), expected);
        assert!(view.gaps.is_empty());
        assert!(matches!(
            record.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        assert_eq!(
            record.content_sha256,
            item.metadata.as_ref().unwrap().sha256
        );
        assert_eq!(record.display_name, name);
        family_sources.push(item.source.clone());
        // Body/structural properties only. Never serialize the full raw package metadata.
        bodies.push(serde_json::json!({"name":name,"source":item.source,"revision":view.revision,
            "content_sha256":record.content_sha256,"body":body.trim(),"units":view.units.len(),"gaps":0}));
    }
    let snapshot = versions(&root, family_sources.clone());
    assert!(snapshot.complete);
    assert_eq!(snapshot.members.len(), 5);
    assert_eq!(snapshot.relations.len(), 10);
    assert!(
        snapshot
            .members
            .iter()
            .all(|m| m.embedded_history == HistoryAvailability::Unknown && m.text_complete)
    );
    assert!(
        snapshot
            .relations
            .iter()
            .all(|r| r.kind == RelationKind::PossibleVersion
                && r.strength == EvidenceStrength::StrongCandidate)
    );
    let unrelated = done
        .items
        .iter()
        .find(|i| {
            i.metadata
                .as_ref()
                .unwrap()
                .name
                .replace('\\', "/")
                .starts_with("other/")
        })
        .unwrap();
    assert_eq!(
        versions(&root, vec![unrelated.source.clone()])
            .members
            .len(),
        1
    );
    drop(root);
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client)).unwrap();
    let count = || {
        root.profile().storage().read_view().query(|connection| connection.query_row(
        "SELECT count(*) FROM sto_commands WHERE owner='ING' AND command_key LIKE 'ing:version:%'", [],
        |row| row.get::<_, i64>(0))).unwrap()
    };
    let before = count();
    let mut times = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        let actual = versions(&root, family_sources.clone());
        assert_eq!(actual.revision_sha256, snapshot.revision_sha256);
        times.push(at.elapsed().as_secs_f64() * 1000.);
    }
    assert_eq!(count(), before);
    times.sort_by(f64::total_cmp);
    let evidence = serde_json::json!({"actual_default_root":true,"actual_appcontainer_parser":true,
        "actual_wps_exports":5,"actual_microsoft_word_editor":false,"authored_content":true,
        "raw_package_personal_properties_archived":false,"input_candidates":7,"byte_duplicates":1,
        "unique_parsed_sources":6,"version_members":5,"all_family_relations":10,
        "history_unknown":true,"all_parsed_bodies_equal_expected_current_body":true,
        "mtime_not_business_time":true,"same_name_unrelated_excluded":true,"bodies":bodies,
        "import_ms":import_ms,"cold_cached_queries":30,"query_p95_ms":times[28],
        "cached_queries_additional_writes":0,"whole_card_accepted":false,"MVP_complete":false});
    std::fs::write(
        workspace.join("artifacts/import/wps-version-root.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    println!(
        "WPS_VERSION_ROOT {}",
        serde_json::json!({"actual_wps_exports":5,"unique_parsed_sources":6,
        "history_unknown":true,"cold_cached_queries":30,"query_p95_ms":times[28],"import_ms":import_ms})
    );
}
