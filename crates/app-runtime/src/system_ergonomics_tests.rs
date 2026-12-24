use super::*;
use crate::desktop_root::DesktopRoot;
use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct TempRegKeyCleanup(String);
impl Drop for TempRegKeyCleanup {
    fn drop(&mut self) {
        let w = wide(&self.0);
        let parent = wide(r"Software\MemoWeaveTest");
        unsafe {
            RegDeleteKeyW(HKEY_CURRENT_USER, w.as_ptr());
            RegDeleteKeyW(HKEY_CURRENT_USER, parent.as_ptr());
        }
    }
}

#[test]
fn autostart_registry_roundtrip_uses_isolated_temp_subkey_and_cleans_up() {
    let subkey = format!(r"Software\MemoWeaveTest\Run-{}", RunId::new());
    let _cleanup = TempRegKeyCleanup(subkey.clone());
    let tmp = tempfile::tempdir().unwrap();
    let store = SystemErgonomicsStore::open_with_subkey(tmp.path(), &subkey);
    assert!(!store.autostart_registered());

    let (saved_on, reg_on) = store
        .save(SystemErgonomicsSettings {
            launch_at_login: true,
            shortcuts_enabled: true,
            quick_search_shortcut: "alt + space".into(),
            toggle_perception_shortcut: "ctrl + shift + m".into(),
            post_meeting_summary_enabled: true,
            close_behavior: WindowCloseBehavior::Ask,
        })
        .unwrap();
    assert!(reg_on);
    assert!(store.autostart_registered());
    assert_eq!(saved_on.quick_search_shortcut, "Alt+Space");
    assert_eq!(saved_on.toggle_perception_shortcut, "Ctrl+Shift+M");
    assert!(tmp.path().join(ERGONOMICS_FILE).is_file());

    // Disable autostart removes value cleanly
    let (_, reg_off) = store
        .save(SystemErgonomicsSettings {
            launch_at_login: false,
            ..saved_on
        })
        .unwrap();
    assert!(!reg_off);
    assert!(!store.autostart_registered());

    // Reject duplicate shortcuts and missing modifier
    assert_eq!(
        store
            .save(SystemErgonomicsSettings {
                launch_at_login: false,
                shortcuts_enabled: true,
                quick_search_shortcut: "Alt+Space".into(),
                toggle_perception_shortcut: "Alt+Space".into(),
                post_meeting_summary_enabled: true,
                close_behavior: WindowCloseBehavior::Ask,
            })
            .unwrap_err()
            .code,
        "duplicate_shortcut"
    );
    assert!(normalize_shortcut_combo("Space").is_err());
}

#[test]
fn post_meeting_summary_card_persists_emits_topics_and_dismisses() {
    let tmp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(tmp.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } = root
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::GetMemorySettings {},
        })
        .unwrap()
    else { panic!() };
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    })
    .unwrap();
    let topic_hits = Arc::new(AtomicUsize::new(0));
    let hits = topic_hits.clone();
    root.native_topics_changed(Arc::new(move |topics| {
        if topics.contains(&"data") && topics.contains(&"notifications") {
            hits.fetch_add(1, Ordering::AcqRel);
        }
    }));

    let rec = MeetingSessionRecorder::default();
    rec.on_meeting_active("腾讯会议", 1_700_000_000_000);
    rec.record_segment("我方", "确认本周五前完成阿波罗三号接口验收并发布。");
    rec.record_segment("远端 · 腾讯会议", "同意，林知微负责跟进测试排期和风险项同步。");
    let finished = rec.on_meeting_ended(1_700_000_180_000).unwrap();
    assert_eq!(finished.segment_count, 2);

    let created = root
        .record_finished_meeting_summary_if_enabled(finished)
        .expect("summary created when enabled");
    assert_eq!(created.meeting_app, "腾讯会议");
    assert_eq!(created.duration_sec, 180);
    assert_eq!(created.speakers.len(), 2);
    assert!(!created.key_points.is_empty());
    assert!(topic_hits.load(Ordering::Acquire) >= 1);

    let DesktopView::PostMeetingSummaries { summaries } = root
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::ListPostMeetingSummaries {},
        })
        .unwrap()
    else { panic!() };
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].id, created.id);

    let DesktopView::PostMeetingSummaryDismissed { id, pending_count } = root
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::DismissPostMeetingSummary {
                id: created.id.clone(),
            },
        })
        .unwrap()
    else { panic!() };
    assert_eq!(id, created.id);
    assert_eq!(pending_count, 0);
}

#[test]
fn default_quick_search_shortcut_is_ctrl_shift_space_and_preserves_custom_persisted() {
    let tmp = tempfile::tempdir().unwrap();
    let fresh = SystemErgonomicsStore::open_with_subkey(tmp.path(), r"Software\MemoWeaveTest\NoWrite");
    assert_eq!(fresh.settings().quick_search_shortcut, "Ctrl+Shift+Space");
    assert_eq!(fresh.settings().toggle_perception_shortcut, "Ctrl+Shift+M");

    // Existing custom shortcut persisted in JSON MUST be preserved intact!
    let custom = serde_json::json!({
        "launch_at_login": false,
        "shortcuts_enabled": true,
        "quick_search_shortcut": "Alt+Shift+Space",
        "toggle_perception_shortcut": "Ctrl+Alt+K",
        "post_meeting_summary_enabled": true
    });
    fs::write(tmp.path().join(ERGONOMICS_FILE), custom.to_string()).unwrap();
    let reopened = SystemErgonomicsStore::open_with_subkey(tmp.path(), r"Software\MemoWeaveTest\NoWrite");
    assert_eq!(reopened.settings().quick_search_shortcut, "Alt+Shift+Space");
    assert_eq!(reopened.settings().toggle_perception_shortcut, "Ctrl+Alt+K");
    assert_eq!(reopened.settings().close_behavior, WindowCloseBehavior::Ask);

    // Updating close_behavior persists cleanly without touching autostart registry
    let updated = reopened
        .set_close_behavior(WindowCloseBehavior::MinimizeToTray)
        .unwrap();
    assert_eq!(updated.close_behavior, WindowCloseBehavior::MinimizeToTray);
    let reloaded = SystemErgonomicsStore::open_with_subkey(tmp.path(), r"Software\MemoWeaveTest\NoWrite");
    assert_eq!(reloaded.settings().close_behavior, WindowCloseBehavior::MinimizeToTray);
    assert_eq!(reloaded.settings().quick_search_shortcut, "Alt+Shift+Space");
}

#[test]
fn post_meeting_summary_refines_deterministic_and_ai_and_materializes_idempotently() {
    let tmp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(tmp.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } = root.handle(&IpcRequest {
        schema_version: 1, request_id: RunId::new(), action: DesktopAction::GetMemorySettings {},
    }).unwrap() else { panic!() };
    root.handle(&IpcRequest {
        schema_version: 1, request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings { enabled: true, expected_policy: settings.policy_revision },
    }).unwrap();

    let rec = MeetingSessionRecorder::default();
    rec.on_meeting_active("飞书会议", 1_794_800_000_000);
    rec.record_segment("林知微", "待办：林知微负责周五前确认网关压测报告并跟进发布。");
    rec.record_segment("陈明", "需要财务团队下周二前完成采购合同审批计划。");
    let finished = rec.on_meeting_ended(1_794_800_600_000).unwrap();
    let card = root.record_finished_meeting_summary_if_enabled(finished).unwrap();

    // 1. Deterministic refine fallback (no model configured -> used_ai = false)
    let DesktopView::PostMeetingSummaryRefined { summary: s_det, used_ai, .. } = root.handle(&IpcRequest {
        schema_version: 1, request_id: RunId::new(),
        action: DesktopAction::RefinePostMeetingSummary { id: card.id.clone() },
    }).unwrap() else { panic!() };
    assert!(!used_ai);
    assert!(!s_det.refined_by_ai);
    assert!(s_det.action_items.len() >= 2);

    // 2. AI refine path via readonly JSON invoker -> used_ai = true
    let ai_invoker = |_: &str| -> Result<String, String> {
        Ok(r#"{"key_points":["网关压测与合同审批进入最终阶段"],"action_items":["林知微：周五前确认压测报告","陈明：下周二前跟进合同审批"]}"#.into())
    };
    let DesktopView::PostMeetingSummaryRefined { summary: s_ai, used_ai: ai_ok, .. } =
        root.refine_post_meeting_summary_with_invoker(&card.id, Some(&ai_invoker)).unwrap() else { panic!() };
    assert!(ai_ok);
    assert!(s_ai.refined_by_ai);
    assert_eq!(s_ai.action_items.len(), 2);

    // 3. Materialize to Timeline + Graph node + speaker edges
    let DesktopView::PostMeetingSummaryMaterialized { summary: m1, timeline_entry_id: e1, graph_node_id: n1, .. } =
        root.handle(&IpcRequest {
            schema_version: 1, request_id: RunId::new(),
            action: DesktopAction::MaterializePostMeetingSummary { id: card.id.clone(), create_graph_node: Some(true) },
        }).unwrap() else { panic!() };
    let node_id = n1.expect("graph node created");
    assert_eq!(m1.materialized_entry_id.as_deref(), Some(e1.as_str()));
    assert_eq!(m1.materialized_node_id.as_deref(), Some(node_id.as_str()));
    let tl = root.kb_store_ref().list_timeline_entries(false).unwrap();
    assert!(tl.iter().any(|e| e.id.to_string() == e1 && e.title == "飞书会议 会议纪要" && e.entry_type == "meeting_summary"));
    assert!(root.kb_store_ref().get_node(&node_id).unwrap().is_some());
    let edges = root.kb_store_ref().list_edges_for_nodes(&[node_id.clone()]).unwrap();
    assert!(edges.len() >= 2 && edges.iter().all(|e| e.relation_label == "参与"));

    // 4. Second materialize call MUST be idempotent (no duplicate Timeline entry or Graph node)
    let DesktopView::PostMeetingSummaryMaterialized { timeline_entry_id: e2, graph_node_id: n2, .. } =
        root.handle(&IpcRequest {
            schema_version: 1, request_id: RunId::new(),
            action: DesktopAction::MaterializePostMeetingSummary { id: card.id.clone(), create_graph_node: Some(true) },
        }).unwrap() else { panic!() };
    assert_eq!(e1, e2);
    assert_eq!(n2.as_deref(), Some(node_id.as_str()));
    assert_eq!(root.kb_store_ref().list_timeline_entries(false).unwrap().len(), tl.len());
}

#[test]
fn reconcile_launch_at_login_restores_missing_or_stale_autostart_entry_and_skips_test_runners() {
    assert!(is_installed_desktop_exe(Path::new(
        r"C:\Users\Alice\AppData\Local\Programs\MemoWeave\memoweave-desktop.exe"
    )));
    assert!(!is_installed_desktop_exe(Path::new(
        r"D:\Projects\MemoWeave\target\debug\deps\memoweave_app_runtime-1234.exe"
    )));
    assert!(!is_installed_desktop_exe(Path::new(
        r"D:\Projects\MemoWeave\target\release\memoweave-desktop.exe"
    )));
    assert!(!is_installed_desktop_exe(
        &std::env::temp_dir().join("memoweave-desktop.exe")
    ));

    let subkey = format!(r"Software\MemoWeaveTest\Reconcile-{}", RunId::new());
    let _cleanup = TempRegKeyCleanup(subkey.clone());
    let tmp = tempfile::tempdir().unwrap();
    let installed_exe = Path::new(r"C:\Program Files\MemoWeave\memoweave-desktop.exe");

    // 1. When launch_at_login == false, reconcile is a no-op and writes nothing.
    let store_off = SystemErgonomicsStore::open_with_subkey(tmp.path(), &subkey);
    assert_eq!(store_off.reconcile_launch_at_login_for_exe(installed_exe), Ok(false));
    assert!(!store_off.autostart_registered());

    // 2. Persist launch_at_login == true, then simulate interactive NSIS upgrade clearing HKCU Run value.
    let (saved, reg) = store_off
        .save(SystemErgonomicsSettings {
            launch_at_login: true,
            ..SystemErgonomicsSettings::default()
        })
        .unwrap();
    assert!(saved.launch_at_login && reg);
    set_autostart_in_subkey(&subkey, AUTOSTART_VALUE_NAME, false, installed_exe).unwrap();
    assert!(!store_off.autostart_registered());

    // 3. Reopen store on startup -> reconcile_launch_at_login_for_exe restores HKCU Run entry!
    let reopened = SystemErgonomicsStore::open_with_subkey(tmp.path(), &subkey);
    assert_eq!(reopened.reconcile_launch_at_login_for_exe(installed_exe), Ok(true));
    assert!(reopened.autostart_registered());
    assert_eq!(
        query_autostart_command_in_subkey(&subkey, AUTOSTART_VALUE_NAME).as_deref(),
        Some(r#""C:\Program Files\MemoWeave\memoweave-desktop.exe" --autostart"#)
    );

    // 4. Subsequent startup reconcile with same exe path is idempotent (returns Ok(false)).
    assert_eq!(reopened.reconcile_launch_at_login_for_exe(installed_exe), Ok(false));

    // 5. If exe moved to a new install dir after upgrade, reconcile updates the command path!
    let moved_exe = Path::new(r"C:\Users\Alice\AppData\Local\Programs\MemoWeave\memoweave-desktop.exe");
    assert_eq!(reopened.reconcile_launch_at_login_for_exe(moved_exe), Ok(true));
    assert_eq!(
        query_autostart_command_in_subkey(&subkey, AUTOSTART_VALUE_NAME).as_deref(),
        Some(r#""C:\Users\Alice\AppData\Local\Programs\MemoWeave\memoweave-desktop.exe" --autostart"#)
    );
}
