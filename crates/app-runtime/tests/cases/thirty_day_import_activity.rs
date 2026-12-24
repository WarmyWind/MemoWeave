use super::*;

fn batch(root: &DesktopRoot, id: RunId) -> ImportBatch {
    let DesktopView::ImportBatchProgress { batch } =
        ask(root, DesktopAction::GetImportBatchProgress { batch: id }).unwrap()
    else {
        panic!("wrong batch")
    };
    batch
}
fn settled(root: &DesktopRoot, id: RunId) -> ImportBatch {
    let start = Instant::now();
    loop {
        let batch = batch(root, id);
        if batch.items.iter().all(|i| {
            !matches!(
                i.state,
                BatchItemState::Queued | BatchItemState::Running | BatchItemState::AwaitingBytes
            )
        }) {
            return batch;
        }
        assert!(start.elapsed() < Duration::from_secs(180));
        std::thread::sleep(Duration::from_millis(75));
    }
}

#[test]
#[ignore = "actual native parser and SQLCipher Root; 30 deliberately assigned historical file mtimes, not inferred business dates"]
fn actual_thirty_day_files_form_one_current_import_through_retry_cancel_and_delete() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let inputs = temp.path().join("inputs");
    std::fs::create_dir(&inputs).unwrap();
    let modified_base = SystemTime::now();
    for i in 0..30 {
        let file = inputs.join(format!("historical-{i:02}.md"));
        std::fs::write(&file, format!("# Authored historical metadata fixture {i}\nThe business occurrence is unknown; importing does not prove adoption or delivery.\n")).unwrap();
        std::fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(modified_base - Duration::from_secs((i + 1) * 86400))
            .unwrap();
    }
    std::fs::write(
        inputs.join("z-invalid.pdf"),
        "Deliberately malformed PDF; expected read failure.",
    )
    .unwrap();
    let client = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let path = temp.path().join("profile");
    let root = DesktopRoot::open_with_import_runtime(&path, None, Some(client.clone())).unwrap();
    memory(&root, true);
    let selected = root
        .stage_selected_batch(FrozenBatch::from_directory(&inputs).unwrap())
        .unwrap();
    assert_eq!(selected.files.len(), 31);
    assert!(page(&root).is_empty());
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: selected.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let original = settled(&root, selected.id);
    assert_eq!(
        original
            .items
            .iter()
            .filter(|i| i.state == BatchItemState::Parsed)
            .count(),
        30
    );
    assert_eq!(
        original
            .items
            .iter()
            .filter(|i| i.state == BatchItemState::Failed)
            .count(),
        1
    );
    let mtimes = original
        .items
        .iter()
        .filter_map(|i| i.metadata.as_ref())
        .filter(|m| m.name.ends_with(".md"))
        .map(|m| m.modified_at.as_ref().unwrap().utc)
        .collect::<Vec<_>>();
    assert_eq!(mtimes.len(), 30);
    let span_days = (*mtimes.iter().max().unwrap() - *mtimes.iter().min().unwrap()).num_days();
    assert_eq!(span_days, 29);
    let id = EntityId::try_from(selected.id.as_uuid()).unwrap();
    assert_eq!(page(&root).len(), 1);
    assert_eq!(page(&root)[0].id, id);
    assert!(page(&root)[0].detail.contains("完整读取30份"));
    assert!(page(&root)[0].detail.contains("未完成1份"));
    assert_eq!(calendar(&root), 1);
    assert_eq!(detail(&root, id).sources.len(), 31);
    assert!(
        detail(&root, id)
            .sources
            .iter()
            .all(|s| s.original_time == "原始发生时间未知")
    );
    for offset in 1..=30 {
        let date = (chrono::Utc::now()
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .date_naive()
            - chrono::Duration::days(offset))
        .to_string();
        let DesktopView::Timeline { items, .. } =
            ask(&root, DesktopAction::TimelinePage { date, cursor: None }).unwrap()
        else {
            panic!("wrong day")
        };
        assert!(items.is_empty());
    }
    let replay = ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: selected.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    );
    assert_eq!(page(&root).len(), 1);
    ask(
        &root,
        DesktopAction::RetryImportBatch { batch: selected.id },
    )
    .unwrap();
    let retried = settled(&root, selected.id);
    for old in original
        .items
        .iter()
        .filter(|i| i.state == BatchItemState::Parsed)
    {
        assert_eq!(
            serde_json::to_value(retried.items.iter().find(|i| i.id == old.id).unwrap()).unwrap(),
            serde_json::to_value(old).unwrap()
        );
    }
    let failed = retried
        .items
        .iter()
        .find(|i| i.state == BatchItemState::Failed)
        .unwrap();
    assert!(
        failed.attempt
            > original
                .items
                .iter()
                .find(|i| i.id == failed.id)
                .unwrap()
                .attempt
    );
    assert_eq!(page(&root).len(), 1);
    assert_eq!(calendar(&root), 1);
    drop(root);
    let root = DesktopRoot::open_with_import_runtime(&path, None, Some(client)).unwrap();
    assert_eq!(page(&root)[0].id, id);
    assert_eq!(detail(&root, id).sources.len(), 31);
    let first = retried
        .items
        .iter()
        .find(|i| i.state == BatchItemState::Parsed)
        .unwrap();
    let removed_label = first.metadata.as_ref().unwrap().name.clone();
    assert!(root.delete_source(&first.source).unwrap().local_complete);
    assert_eq!(detail(&root, id).sources.len(), 30);
    assert!(
        !serde_json::to_string(&detail(&root, id))
            .unwrap()
            .contains(&removed_label)
    );
    assert!(page(&root)[0].detail.contains("加入30份"));
    let g = graph(&root, id);
    assert_eq!(g.nodes.len(), 31);
    assert_eq!(g.edges.len(), 30);
    g.validate().unwrap();
    ask(
        &root,
        DesktopAction::CancelImportBatch { batch: selected.id },
    )
    .unwrap();
    assert_eq!(page(&root).len(), 1);
    assert!(page(&root)[0].detail.contains("已取消"));
    assert_eq!(detail(&root, id).sources.len(), 30);
    for item in &retried.items {
        if item.id != first.id {
            assert!(root.delete_source(&item.source).unwrap().local_complete);
        }
    }
    assert!(page(&root).is_empty());
    assert_eq!(calendar(&root), 0);
    assert!(ask(&root, DesktopAction::EventDetail { event_id: id }).is_err());
    assert!(
        ask(
            &root,
            DesktopAction::GetMemoryGraph {
                event: Some(id),
                after: None
            }
        )
        .is_err()
    );
    let record = serde_json::json!({"actual_root":true,"actual_native_parser":true,"authored_files":31,"historical_mtime_dates":30,"mtime_span_days":span_days,"business_time_unknown":true,"logical_actions":1,"calendar_records":1,"old_timeline_days_empty":30,"parse_counts":{"parsed":30,"failed":1},"replay_accepted":replay.is_ok(),"parse_retries_preserve_success":true,"cold_same_action":true,"deleted_source_hidden":true,"after_one_delete_visible_sources":30,"after_one_delete_graph_nodes":31,"after_one_delete_graph_edges":30,"cancel_preserves_one_action":true,"all_sources_deleted_hides_action":true,"model_invoked":false,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/import")).unwrap();
    std::fs::write(
        workspace.join("artifacts/import/thirty-day-activity.json"),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
}
