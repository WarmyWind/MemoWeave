//! Actual Root/read policy/SQLCipher/TSK. Calendar and extraction inputs below
//! are authored controls; this is not model quality or native banner evidence.
use super::*;
use memoweave_memory::{Entity, EntityKind};
use memoweave_tasks::*;
use memoweave_understanding::{association::CatalogSnapshot, extraction::*};
fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}
fn policy(root: &DesktopRoot) -> u64 {
    root.profile.policy().cache_stamp().unwrap().epochs.policy
}
fn task(root: &DesktopRoot, id: EntityId) -> TaskRecord {
    root.modules.tasks.task(id, &UseScope::LongTerm).unwrap()
}
fn seed(root: &DesktopRoot, due: &str) -> (EntityId, EvidenceRef) {
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(root),
        },
    )
    .unwrap();
    ask(
        root,
        DesktopAction::SetOwnerProfile {
            display_name: "Authored reminder control".into(),
            expected_revision: None,
            expected_policy: policy(root),
        },
    )
    .unwrap();
    let project = EntityId::new();
    let owner = root.profile.identity().owner;
    root.modules
        .memory
        .create_entity(
            Entity {
                id: project,
                kind: EntityKind::Project,
                name: "灯塔".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            root.profile.policy().cache_stamp().unwrap().epochs,
        )
        .unwrap();
    let text = format!("请你{due}前核对灯塔预算。");
    let (reference, epochs) = root
        .user_inputs
        .publish("Explicit authored reminder control", policy(root), |_| {
            text.clone()
        })
        .unwrap();
    let request = ExtractionRequest {
        operation_id: JobId::new(),
        primary: reference.clone(),
        use_scope: UseScope::LongTerm,
        context: ExtractionContext {
            current_user: owner,
            speaker: Some(owner),
            listener: Some(owner),
            current_project: Some(project),
            catalog_ids: vec![owner, project],
            context_evidence: vec![reference.clone()],
            existing_tasks: vec![],
        },
    };
    let catalog =
        CatalogSnapshot::read(&root.modules.memory, &request.context.catalog_ids).unwrap();
    let source = root
        .modules
        .sources
        .current(&reference.source, &UseScope::LongTerm)
        .unwrap();
    let proposals = validate_extraction(
        &request,
        &source,
        &text,
        RawExtraction {
            intent: ExtractionIntent::Assignment,
            tasks: vec![RawTaskMention {
                quote: text.clone(),
                goal_quote: "核对灯塔预算".into(),
                assignee_quote: "你".into(),
                due_quote: due.into(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: "灯塔".into(),
                requirements_quote: String::new(),
            }],
        },
        &catalog,
    )
    .unwrap();
    // An independent owning-module producer seeds an explicitly authored
    // extraction. It does not replace Root's production admission or IPC.
    let producer = TaskRepository::new(
        root.profile.storage().module_writer("TSK").unwrap(),
        root.profile.storage().read_view(),
        root.modules.sources.clone(),
        root.modules.memory.clone(),
        root.modules.canonical.clone(),
        Arc::new(|_| true),
    );
    let receipt = producer
        .adopt(AssignmentBatch {
            operation: RunId::new(),
            current_user: owner,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: request.operation_id,
                model_identity: "authored-calendar-control-no-model-inference".into(),
                input: reference.clone(),
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: epochs,
                use_scope: UseScope::LongTerm,
            },
        })
        .unwrap();
    (
        receipt.items[0].task_id.expect("authored assignment"),
        reference,
    )
}
fn reminders(root: &DesktopRoot) -> Arc<crate::desktop_reminders::DesktopReminders> {
    root.reminders.as_ref().unwrap().clone()
}
#[test]
fn default_off_reads_do_not_register_or_grant_and_corrupt_preferences_preserve_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(temp.path(), None).unwrap();
    let before = root.profile.policy().snapshot().unwrap();
    for _ in 0..10 {
        let DesktopView::SystemReminders { status, items } =
            ask(&root, DesktopAction::GetSystemReminders { list: true }).unwrap()
        else {
            panic!("view")
        };
        assert!(!status.enabled);
        assert!(!status.registration_ready);
        assert_eq!(status.permission, "not_requested");
        assert!(items.is_empty());
    }
    assert!(ask(&root, DesktopAction::ProbeSystemNotifications {}).is_err());
    assert!(
        ask(
            &root,
            DesktopAction::SetSystemReminders {
                enabled: true,
                expected_revision: 0
            }
        )
        .is_err()
    );
    assert!(
        ask(
            &root,
            DesktopAction::SetSystemReminders {
                enabled: true,
                expected_revision: 99
            }
        )
        .is_err()
    );
    assert_eq!(
        root.profile.policy().snapshot().unwrap().epochs,
        before.epochs
    );
    assert!(root.profile.policy().snapshot().unwrap().grants.is_empty());
    root.profile
        .protected_document("system-reminders.aead", "NTF-reminders-v1")
        .unwrap()
        .write(b"{invalid")
        .unwrap();
    drop(root);
    let root = DesktopRoot::open(temp.path(), None).unwrap();
    assert!(root.reminders.is_none());
    assert!(ask(&root, DesktopAction::GetSystemReminders { list: true }).is_err());
    assert!(ask(&root, DesktopAction::GetStatus {}).is_ok());
    assert!(root.profile.policy().snapshot().unwrap().grants.is_empty());
}

#[test]
fn com_embedding_requires_explicit_notification_profile_and_rejects_duplicates() {
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().to_string_lossy().into_owned();
    for args in [
        vec!["-Embedding".into()],
        vec!["--toast-activated".into()],
        vec!["--profile".into(), profile.clone(), "-Embedding".into()],
        vec![
            "--profile".into(),
            profile.clone(),
            "--toast-activated".into(),
            "-Embedding".into(),
            "-Embedding".into(),
        ],
    ] {
        let core = startup_arguments(args, None, None);
        assert!(
            core.handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {}
            })
            .is_err()
        );
    }
    let core = startup_arguments(
        vec![
            "--profile".into(),
            profile,
            "--toast-activated".into(),
            "-Embedding".into(),
        ],
        None,
        None,
    );
    assert!(
        core.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::GetMemorySettings {}
        })
        .is_ok()
    );
}

#[test]
fn snooze_and_deadline_change_invalidate_previous_generation_and_source_deletion_denies_task() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(temp.path(), None).unwrap();
    let (id, reference) = seed(&root, "2099年11月20日");
    let original = task(&root, id);
    ask(
        &root,
        DesktopAction::ControlWorkTask {
            task: original.task.revision.clone(),
            control: TaskControl::Snooze15Minutes,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let snoozed = task(&root, id);
    assert_eq!(snoozed.task.due, original.task.due);
    assert!(snoozed.reminder_generation > original.reminder_generation);
    let delay = snoozed.snoozed_until.as_ref().unwrap().utc - chrono::Utc::now();
    assert!(delay.num_seconds() >= 890 && delay.num_seconds() <= 900);
    let DesktopView::WorkTask { task: view } =
        ask(&root, DesktopAction::GetWorkTask { id }).unwrap()
    else {
        panic!("task")
    };
    assert!(view.snoozed_until.is_some());
    ask(
        &root,
        DesktopAction::SetWorkTaskDeadline {
            task: snoozed.task.revision.clone(),
            date: "2099-11-21".into(),
            time: Some("15:30".into()),
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let changed = task(&root, id);
    assert!(changed.reminder_generation > snoozed.reminder_generation);
    assert!(changed.snoozed_until.is_none());
    assert!(
        ask(
            &root,
            DesktopAction::ControlWorkTask {
                task: original.task.revision.clone(),
                control: TaskControl::Complete,
                expected_policy: policy(&root)
            }
        )
        .is_err()
    );
    assert!(
        root.delete_source(&reference.source)
            .unwrap()
            .local_complete
    );
    assert!(ask(&root, DesktopAction::GetWorkTask { id }).is_err());
    let _ = reminders(&root);
}

#[test]
fn cold_ledger_click_rechecks_generation_and_hides_dates_after_withdrawal() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(temp.path(), None).unwrap();
    let (id, _) = seed(&root, "2099年11月20日");
    let record = task(&root, id);
    let token = RunId::new();
    let scheduled = now();
    // Explicit authored post-crash Pending control. No OS call was made.
    let raw=serde_json::to_vec(&serde_json::json!({"schema_version":1,"revision":7,"enabled":false,"rows":[{"token":token,"key":"authored-post-crash-control","target":[id,record.reminder_generation],"scheduled":scheduled,"until_ms":scheduled.utc.timestamp_millis()+300000,"date_only":true,"outcome_unknown":true,"state":"pending","read":false,"dismissed":false}],"omitted":0})).unwrap();
    root.profile
        .protected_document("system-reminders.aead", "NTF-reminders-v1")
        .unwrap()
        .write(&raw)
        .unwrap();
    drop(root);
    let root = DesktopRoot::open(temp.path(), None).unwrap();
    let DesktopView::SystemReminders { status, items } =
        ask(&root, DesktopAction::GetSystemReminders { list: true }).unwrap()
    else {
        panic!("view")
    };
    assert_eq!(status.revision, 7);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].state, "unknown");
    assert!(items[0].scheduled_at.is_some());
    assert!(matches!(
        ask(&root, DesktopAction::OpenSystemReminder { token }).unwrap(),
        DesktopView::WorkTask { .. }
    ));
    ask(
        &root,
        DesktopAction::SetWorkTaskDeadline {
            task: record.task.revision.clone(),
            date: "2099-11-22".into(),
            time: None,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    assert!(ask(&root, DesktopAction::OpenSystemReminder { token }).is_err());
    let DesktopView::SystemReminders { items, .. } =
        ask(&root, DesktopAction::GetSystemReminders { list: true }).unwrap()
    else {
        panic!("view")
    };
    assert!(items[0].title.is_none());
    assert!(items[0].scheduled_at.is_none());
    assert!(!items[0].date_only);
    assert!(!items[0].outcome_unknown);
    assert_eq!(items[0].action, "unavailable");
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let DesktopView::SystemReminders { status, items } =
        ask(&root, DesktopAction::GetSystemReminders { list: true }).unwrap()
    else {
        panic!("view")
    };
    assert!(items.is_empty());
    assert_eq!(status.unread, 0);
    assert!(ask(&root, DesktopAction::GetWorkTask { id }).is_err());
    assert!(ask(&root, DesktopAction::OpenSystemReminder { token }).is_err());
    // Forged UUIDs neither disclose a title nor resolve another task.
    assert!(
        ask(
            &root,
            DesktopAction::OpenSystemReminder {
                token: RunId::new()
            }
        )
        .is_err()
    );
}

#[test]
fn foreground_deadline_edit_waits_for_background_reminder_page_instead_of_false_stale_error() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(temp.path(), None).unwrap();
    let (id, _) = seed(&root, "2099年11月20日");
    let action = DesktopAction::SetWorkTaskDeadline {
        task: task(&root, id).task.revision.clone(),
        date: "2099-11-23".into(),
        time: None,
        expected_policy: policy(&root),
    };
    let held = root.task_edits.lock().unwrap();
    let other = root.clone();
    let worker = std::thread::spawn(move || ask(&other, action));
    std::thread::sleep(Duration::from_millis(50));
    drop(held);
    assert!(worker.join().unwrap().is_ok());
    assert_eq!(
        task(&root, id).task.due.primary_value(),
        serde_json::json!("2099-11-23")
    );
}

#[test]
#[ignore = "compiled authored Root profile for actual native GUI; no model inference"]
fn freeze_native_reminder_control_profile() {
    let out = PathBuf::from(
        std::env::var_os("MEMOWEAVE_REMINDER_PROFILE").expect("explicit isolated output"),
    );
    assert!(!out.exists());
    std::fs::create_dir_all(&out).unwrap();
    let root = DesktopRoot::open(&out.join("profile"), None).unwrap();
    let (id, reference) = seed(&root, "2099年11月20日");
    std::fs::write(out.join("manifest.json"),serde_json::to_vec_pretty(&serde_json::json!({"task":id,"source":reference.source,"actual_root_reads":true,"authored_extraction_and_deadline":true,"model_inference":false})).unwrap()).unwrap();
}

#[test]
#[ignore = "explicit deletion through actual Root for an isolated native reminder fixture"]
fn delete_native_reminder_fixture_source() {
    let out = PathBuf::from(
        std::env::var_os("MEMOWEAVE_REMINDER_PROFILE").expect("explicit isolated fixture"),
    );
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let out = out.canonicalize().unwrap();
    assert_eq!(out.parent().unwrap(), workspace.join(".local"));
    assert!(
        out.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("ntf-reminders-")
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["authored_extraction_and_deadline"], true);
    assert_eq!(manifest["model_inference"], false);
    let source: SourceRef = serde_json::from_value(manifest["source"].clone()).unwrap();
    let id: EntityId = serde_json::from_value(manifest["task"].clone()).unwrap();
    let root = DesktopRoot::open(&out.join("profile"), None).unwrap();
    assert!(ask(&root, DesktopAction::GetWorkTask { id }).is_ok());
    let report = root.delete_source(&source).unwrap();
    assert!(report.local_complete);
    assert!(ask(&root, DesktopAction::GetWorkTask { id }).is_err());
    std::fs::write(out.join("source-deletion-control.json"),serde_json::to_vec_pretty(&serde_json::json!({"actual_Root_lifecycle":true,"native_GUI_delete_button":false,"isolated_fixture_source_only":true,"task_re_read_denied":true})).unwrap()).unwrap();
}
