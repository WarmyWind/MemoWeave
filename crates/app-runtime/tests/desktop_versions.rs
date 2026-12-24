#![cfg(windows)]
//! Actual default Root + pinned AppContainer parser; authored content, no model.
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_batch::FrozenBatch};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{
    batch_jobs::*, document_version_rules::*, document_versions::VersionSnapshot,
    importers::ImportWorkerClient,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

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
fn policy(root: &DesktopRoot) -> u64 {
    root.profile().policy().cache_stamp().unwrap().epochs.policy
}
fn batch(root: &DesktopRoot, id: RunId) -> ImportBatch {
    let DesktopView::ImportBatchProgress { batch } =
        ask(root, DesktopAction::GetImportBatchProgress { batch: id }).unwrap()
    else {
        panic!("wrong view")
    };
    batch
}
fn versions(root: &DesktopRoot, sources: Vec<SourceRef>) -> VersionSnapshot {
    let DesktopView::DocumentVersions { snapshot } =
        ask(root, DesktopAction::GetDocumentVersions { sources }).unwrap()
    else {
        panic!("wrong view")
    };
    snapshot
}
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}
fn memory(root: &DesktopRoot, enabled: bool) {
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy: policy(root),
        },
    )
    .unwrap();
}

#[test]
#[ignore = "actual pinned local AppContainer parser and default Root version integration"]
fn actual_versions_survive_cold_root_without_adopting_mtime_or_unrelated_names() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    std::fs::create_dir_all(input.join("other")).unwrap();
    let common = "Explicitly authored fixture. The lighthouse project budget requires checking the original receipts, keeping separate review records, recording unresolved questions, and seeking the responsible person's confirmation before a submission. No statement in this file proves the actual work was completed. ";
    for (i, day) in [15, 2, 11, 1, 7].into_iter().enumerate() {
        let p = input.join(format!("budget-v{}.txt", i + 1));
        std::fs::write(
            &p,
            format!("{common}\nProposed ceiling: {}.00 yuan.\n", (i + 1) * 100),
        )
        .unwrap();
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_762_000_000 + day * 86400))
            .unwrap();
    }
    std::fs::copy(input.join("budget-v3.txt"), input.join("z-copy.txt")).unwrap();
    std::fs::write(input.join("other/budget-v1.txt"),"Unrelated authored fixture: inventory of plant seeds, botanical classification, soil acidity and annual rainfall. There is no budget or project relationship to the other files.").unwrap();
    std::fs::copy(
        workspace().join("artifacts/import/fixtures/docx_chinese.docx"),
        input.join("format-control.docx"),
    )
    .unwrap();
    let client = Arc::new(
        ImportWorkerClient::open(
            &workspace(),
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client.clone())).unwrap();
    memory(&root, true);
    let preview = root
        .stage_selected_batch(FrozenBatch::from_directory(&input).unwrap())
        .unwrap();
    assert_eq!(preview.candidate_files, 8);
    assert_eq!(preview.duplicate_files, 1);
    assert_eq!(preview.files.len(), 7);
    assert_eq!(
        preview.files.iter().map(|f| f.aliases.len()).sum::<usize>(),
        1
    );
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: preview.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let start = Instant::now();
    let done = loop {
        let b = batch(&root, preview.id);
        if b.items.iter().all(|i| i.state == BatchItemState::Parsed) {
            break b;
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "{}",
            serde_json::to_string(&b).unwrap()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let import_ms = start.elapsed().as_secs_f64() * 1000.;
    let seed = done
        .items
        .iter()
        .find(|i| i.metadata.as_ref().unwrap().name == "budget-v1.txt")
        .unwrap()
        .source
        .clone();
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
        .unwrap()
        .source
        .clone();
    let snapshot = versions(&root, vec![seed.clone()]);
    assert!(snapshot.complete);
    assert_eq!(snapshot.members.len(), 5);
    // One seed returns its four direct relationships, not inferred edges
    // between other members. Asking all five seeds checks all ten pairs.
    assert_eq!(snapshot.relations.len(), 4);
    let family = versions(
        &root,
        snapshot.members.iter().map(|m| m.source.clone()).collect(),
    );
    assert_eq!(family.relations.len(), 10);
    assert!(
        snapshot
            .members
            .iter()
            .all(|m| m.embedded_history == HistoryAvailability::Unknown
                && m.text_complete
                && m.modified_at.is_some())
    );
    assert!(snapshot.members.iter().all(|m| m.source != unrelated));
    assert!(
        snapshot
            .relations
            .iter()
            .all(|r| r.kind == RelationKind::PossibleVersion
                && r.strength == EvidenceStrength::StrongCandidate)
    );
    for item in &done.items {
        let (record, _) = root.imported_source(&item.source).unwrap();
        assert_eq!(record.display_name, item.metadata.as_ref().unwrap().name);
        assert!(matches!(
            record.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
    }
    let docx = done
        .items
        .iter()
        .find(|i| i.metadata.as_ref().unwrap().name.ends_with(".docx"))
        .unwrap()
        .source
        .clone();
    let control = versions(&root, vec![docx]);
    assert_eq!(control.members.len(), 1);
    assert_eq!(
        control.members[0].embedded_history,
        HistoryAvailability::Unknown
    );
    let indexed: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT count(*) FROM ing_document_version_inputs",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(indexed, 7);
    drop(root);
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client)).unwrap();
    // UND/NTF recover independently after opening Root. Measure the ING
    // version command ledger rather than assuming all background work stops.
    let version_commits = || {
        root.profile().storage().read_view().query(|c|c.query_row("SELECT count(*),coalesce(max(memory_seq),0) FROM sto_commands WHERE owner='ING' AND command_key LIKE 'ing:version:%'",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))).unwrap()
    };
    let seq = version_commits();
    let mut times = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        let s = versions(&root, vec![seed.clone()]);
        assert_eq!(s.revision_sha256, snapshot.revision_sha256);
        times.push(at.elapsed().as_secs_f64() * 1000.);
    }
    assert_eq!(version_commits(), seq);
    times.sort_by(f64::total_cmp);
    let blocked = snapshot
        .members
        .iter()
        .find(|m| m.source != seed)
        .unwrap()
        .source
        .clone();
    let mut grants = root.profile().policy().snapshot().unwrap().grants;
    for grant in &mut grants {
        grant
            .resources
            .retain(|r| r.id != format!("root-import-{}", blocked.stream_id));
    }
    grants.retain(|g| !g.resources.is_empty());
    root.profile()
        .policy()
        .replace_grants(policy(&root), grants, "explicit-version-test-source-revoke")
        .unwrap();
    let filtered = versions(&root, vec![seed.clone()]);
    assert_eq!(filtered.members.len(), 4);
    assert!(filtered.members.iter().all(|m| m.source != blocked));
    let deleted = filtered
        .members
        .iter()
        .find(|m| m.source != seed)
        .unwrap()
        .source
        .clone();
    assert!(root.delete_source(&deleted).unwrap().local_complete);
    assert_eq!(versions(&root, vec![seed.clone()]).members.len(), 3);
    let remaining: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT count(*) FROM ing_document_version_inputs WHERE source_key=?1",
                [deleted.idempotency_key()],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(remaining, 0);
    memory(&root, false);
    assert!(
        ask(
            &root,
            DesktopAction::GetDocumentVersions {
                sources: vec![seed]
            }
        )
        .is_err()
    );
    let metrics = serde_json::json!({"actual_default_root":true,"actual_appcontainer_parser":true,"authored_inputs":8,"unique_parsed_sources":7,"byte_duplicates":1,"version_members":5,"single_seed_edges":4,"all_five_seed_edges":10,"same_name_unrelated_excluded":true,"mtime_never_promoted":true,"history_unknown":true,"actual_office_wps_editor":false,"cold_cached_queries":30,"query_p95_ms":times[28],"cached_queries_additional_writes":0,"import_ms":import_ms,"source_revocation_filtered":true,"source_deletion_purges_index":true,"memory_off_denied":true,"forced_import_questions":0,"whole_card_accepted":false});
    std::fs::create_dir_all(workspace().join("artifacts/import")).unwrap();
    std::fs::write(
        workspace().join("artifacts/import/version-root.json"),
        serde_json::to_vec_pretty(&metrics).unwrap(),
    )
    .unwrap();
    println!("VERSION_ROOT {metrics}");
}
