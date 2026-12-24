#![cfg(windows)]
//! Actual native batch ledger, parser, timeline, detail, graph and permissions.
use chrono::Datelike;
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_batch::FrozenBatch};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{batch_jobs::*, importers::ImportWorkerClient};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

#[path = "cases/thirty_day_import_activity.rs"]
mod thirty_day;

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
fn day() -> String {
    chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .date_naive()
        .to_string()
}
fn page(root: &DesktopRoot) -> Vec<TimelineItem> {
    let DesktopView::Timeline { items, .. } = ask(
        root,
        DesktopAction::TimelinePage {
            date: day(),
            cursor: None,
        },
    )
    .unwrap() else {
        panic!("wrong timeline view")
    };
    items
}
fn detail(root: &DesktopRoot, id: EntityId) -> Box<EventDetail> {
    let DesktopView::EventDetail { detail } =
        ask(root, DesktopAction::EventDetail { event_id: id }).unwrap()
    else {
        panic!("wrong detail view")
    };
    detail
}
fn graph(root: &DesktopRoot, id: EntityId) -> memoweave_memory_graph::GraphSlice {
    let DesktopView::MemoryGraph { graph } = ask(
        root,
        DesktopAction::GetMemoryGraph {
            event: Some(id),
            after: None,
        },
    )
    .unwrap() else {
        panic!("wrong graph view")
    };
    graph
}
fn calendar(root: &DesktopRoot) -> u32 {
    let at = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
    let DesktopView::Calendar { days, .. } = ask(
        root,
        DesktopAction::CalendarOverview {
            year: at.year(),
            month: Some(at.month() as u8),
        },
    )
    .unwrap() else {
        panic!("wrong calendar view")
    };
    days.iter().find(|d| d.date == day()).unwrap().records
}

#[test]
fn choosing_or_rejected_adoption_never_creates_a_timeline_import_action() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("preview.txt");
    std::fs::write(&input, "Explicit preview, no adoption").unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    memory(&root, true);
    let selection = root
        .stage_selected_batch(FrozenBatch::from_files(&[input]).unwrap())
        .unwrap();
    assert!(page(&root).is_empty());
    assert_eq!(calendar(&root), 0);
    assert!(
        ask(
            &root,
            DesktopAction::AdoptImportBatch {
                batch: selection.id,
                purpose: ImportUse::Background,
                expected_policy: policy(&root)
            }
        )
        .is_err()
    );
    assert!(page(&root).is_empty());
    assert_eq!(calendar(&root), 0);
}

#[test]
#[ignore = "actual pinned AppContainer parser; native import activity and cold Root"]
fn actual_import_is_one_durable_action_with_current_sources_and_never_backdates_work() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let inputs = temp.path().join("inputs");
    std::fs::create_dir(&inputs).unwrap();
    let first = "Explicit authored import activity alpha. The material date is unknown.";
    let second = "Explicit authored import activity beta. Importing is not business delivery.";
    std::fs::write(inputs.join("alpha.txt"), first).unwrap();
    std::fs::write(inputs.join("beta.md"), second).unwrap();
    std::fs::copy(inputs.join("alpha.txt"), inputs.join("z-copy.txt")).unwrap();
    for name in ["alpha.txt", "beta.md", "z-copy.txt"] {
        std::fs::File::options()
            .write(true)
            .open(inputs.join(name))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000))
            .unwrap();
    }
    let client = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client.clone())).unwrap();
    memory(&root, true);
    let preview = root
        .stage_selected_batch(FrozenBatch::from_directory(&inputs).unwrap())
        .unwrap();
    assert!(page(&root).is_empty());
    assert_eq!(preview.files.len(), 2);
    assert_eq!(preview.duplicate_files, 1);
    let before = chrono::Utc::now();
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: preview.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let at = Instant::now();
    let batch = loop {
        let DesktopView::ImportBatchProgress { batch } = ask(
            &root,
            DesktopAction::GetImportBatchProgress { batch: preview.id },
        )
        .unwrap() else {
            panic!("wrong batch view")
        };
        if batch
            .items
            .iter()
            .all(|i| i.state == BatchItemState::Parsed)
        {
            break batch;
        }
        assert!(at.elapsed() < Duration::from_secs(120));
        std::thread::sleep(Duration::from_millis(50));
    };
    let items = page(&root);
    assert_eq!(items.len(), 1);
    let id = items[0].id;
    assert_eq!(id.as_uuid(), preview.id.as_uuid());
    assert_eq!(items[0].title, "发起资料导入");
    assert!(items[0].detail.contains("2份资料"));
    assert!(items[0].occurred_at.utc >= before - chrono::Duration::milliseconds(1));
    assert_eq!(calendar(&root), 1);
    let event = detail(&root, id);
    assert_eq!(event.stage, "import_started");
    assert_eq!(event.sources.len(), 2);
    assert!(event.actor.is_none());
    assert!(event.project.is_none());
    assert_eq!(event.contribution, "unknown");
    assert!(!event.review_available);
    assert!(
        event
            .summary
            .as_ref()
            .unwrap()
            .contains("不代表资料原始发生时间或最终采用")
    );
    let bodies = event
        .sources
        .iter()
        .flat_map(|s| s.units.iter())
        .map(|u| u.text.as_str())
        .collect::<Vec<_>>();
    assert!(bodies.contains(&first));
    assert!(bodies.contains(&second));
    assert!(
        event
            .sources
            .iter()
            .all(|s| s.original_time == "原始发生时间未知")
    );
    for item in &batch.items {
        let (record, _) = root.imported_source(&item.source).unwrap();
        assert!(matches!(
            record.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
    }
    let g = graph(&root, id);
    assert_eq!(g.center, Some(format!("event:{id}")));
    assert_eq!(g.nodes.len(), 3);
    assert_eq!(g.edges.len(), 2);
    let DesktopView::MemoryGraph { graph: overview } = ask(
        &root,
        DesktopAction::GetMemoryGraph {
            event: None,
            after: None,
        },
    )
    .unwrap() else {
        panic!("wrong graph overview")
    };
    assert_eq!(overview.nodes.len(), 3);
    assert_eq!(overview.edges.len(), 2);
    assert!(overview.nodes.iter().any(|n| n.id == format!("event:{id}")));
    let DesktopView::Located {
        event_id,
        date,
        cursor,
    } = ask(&root, DesktopAction::LocateEvent { event_id: id }).unwrap()
    else {
        panic!("wrong locate view")
    };
    assert_eq!(event_id, id);
    assert_eq!(date, day());
    assert!(cursor.is_some());
    drop(root);
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client)).unwrap();
    assert_eq!(page(&root)[0].id, id);
    assert_eq!(calendar(&root), 1);
    assert_eq!(detail(&root, id).sources.len(), 2);
    let commands = || {
        root.profile().storage().read_view().query(|c|c.query_row("SELECT count(*) FROM sto_commands WHERE owner='ING' AND command_key LIKE 'ing:batch:%'",[],|r|r.get::<_,i64>(0))).unwrap()
    };
    let baseline = commands();
    let mut times = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        assert_eq!(page(&root).len(), 1);
        times.push(at.elapsed().as_secs_f64() * 1000.);
    }
    assert_eq!(commands(), baseline);
    times.sort_by(f64::total_cmp);
    let removed = &batch.items[0].source;
    let mut grants = root.profile().policy().snapshot().unwrap().grants;
    for grant in &mut grants {
        grant
            .resources
            .retain(|r| r.id != format!("root-import-{}", removed.stream_id));
    }
    grants.retain(|g| !g.resources.is_empty());
    root.profile()
        .policy()
        .replace_grants(
            policy(&root),
            grants,
            "explicit-import-activity-source-revoke",
        )
        .unwrap();
    let remaining = detail(&root, id);
    assert_eq!(remaining.sources.len(), 1);
    assert!(
        !remaining
            .sources
            .iter()
            .any(|s| s.label == batch.items[0].metadata.as_ref().unwrap().name)
    );
    assert!(page(&root)[0].detail.contains("1份资料"));
    assert_eq!(graph(&root, id).nodes.len(), 2);
    let DesktopView::MemoryGraph { graph: overview } = ask(
        &root,
        DesktopAction::GetMemoryGraph {
            event: None,
            after: None,
        },
    )
    .unwrap() else {
        panic!("wrong graph overview")
    };
    assert_eq!(overview.nodes.len(), 2);
    assert_eq!(calendar(&root), 1);
    assert!(
        root.delete_source(&batch.items[1].source)
            .unwrap()
            .local_complete
    );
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
    memory(&root, false);
    assert!(
        ask(
            &root,
            DesktopAction::TimelinePage {
                date: day(),
                cursor: None
            }
        )
        .is_err()
    );
    let metrics = serde_json::json!({"actual_default_root":true,"actual_appcontainer_parser":true,"inputs":3,"unique_sources":2,"byte_duplicates":1,"logical_import_actions":1,"cold_reopen_same_id":true,"preview_creates_no_event":true,"source_occurrence_still_unknown":true,"current_source_revocation_filters_detail_count_and_graph":true,"all_sources_unavailable_hides_activity":true,"memory_off_denies":true,"timeline_queries":30,"timeline_query_p95_ms":times[28],"additional_ing_batch_writes":0,"whole_card_accepted":false,"MVP_complete":false});
    std::fs::write(
        workspace.join("artifacts/import/import-activity-root.json"),
        serde_json::to_vec_pretty(&metrics).unwrap(),
    )
    .unwrap();
    println!("IMPORT_ACTIVITY_ROOT {metrics}");
}
