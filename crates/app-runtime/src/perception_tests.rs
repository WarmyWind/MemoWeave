use crate::desktop_root::DesktopRoot;
use crate::perception_coalescer::*;
use crate::perception_policy::*;
use chrono::{FixedOffset, TimeZone};
use memoweave_desktop::*;
use memoweave_domain::*;

fn sched_rule(id: &str, label: &str, days: &[u8], start: &str, end: &str, scope: &str) -> PerceptionScheduleRule {
    PerceptionScheduleRule {
        id: id.into(),
        label: label.into(),
        enabled: true,
        days_of_week: days.to_vec(),
        start_hm: start.into(),
        end_hm: end.into(),
        scope: scope.into(),
    }
}

#[test]
fn schedule_eval_handles_cross_midnight_sun_mon_overlap_snooze_and_dst() {
    let tz = FixedOffset::east_opt(8 * 3600).unwrap();
    let mut policy = PerceptionPolicy::default();
    let mon_0130 = tz.with_ymd_and_hms(2026, 12, 21, 1, 30, 0).unwrap(); // Monday
    assert!(evaluate_schedule(&policy, mon_0130, PerceptionChannel::Audio).active);

    policy.schedule_enabled = true;
    policy.schedules = vec![
        sched_rule("sun_night", "周日晚班", &[7], "22:00", "02:00", "both"),
        sched_rule("day_a", "上午", &[1], "09:00", "12:00", "audio"),
        sched_rule("day_b", "午间重叠", &[1], "11:00", "15:00", "audio"),
    ];
    let ev = evaluate_schedule(&policy, mon_0130, PerceptionChannel::Screen);
    assert!(ev.active, "Sunday 22:00-02:00 must wrap into Monday 01:30");
    assert_eq!(ev.active_rule_label.as_deref(), Some("周日晚班"));
    assert_eq!(
        ev.next_transition_ms,
        Some(tz.with_ymd_and_hms(2026, 12, 21, 2, 0, 0).unwrap().to_utc().timestamp_millis())
    );

    let mon_0200 = tz.with_ymd_and_hms(2026, 12, 21, 2, 0, 0).unwrap();
    assert!(!evaluate_schedule(&policy, mon_0200, PerceptionChannel::Audio).active);

    let sun_2159 = tz.with_ymd_and_hms(2026, 12, 20, 21, 59, 0).unwrap();
    assert!(!evaluate_schedule(&policy, sun_2159, PerceptionChannel::Audio).active);

    // Overlapping rules merge: 10:00 ends at 15:00, not 12:00; screen scope excluded.
    let mon_1000 = tz.with_ymd_and_hms(2026, 12, 21, 10, 0, 0).unwrap();
    let audio_ev = evaluate_schedule(&policy, mon_1000, PerceptionChannel::Audio);
    assert!(audio_ev.active);
    assert_eq!(
        audio_ev.next_transition_ms,
        Some(tz.with_ymd_and_hms(2026, 12, 21, 15, 0, 0).unwrap().to_utc().timestamp_millis())
    );
    assert!(!evaluate_schedule(&policy, mon_1000, PerceptionChannel::Screen).active);

    // Snooze overrides active schedule.
    let snooze = mon_1000.to_utc().timestamp_millis() + 3_600_000;
    policy.snooze_until_ms = Some(snooze);
    let sn = evaluate_schedule(&policy, mon_1000, PerceptionChannel::Audio);
    assert!(!sn.active);
    assert_eq!(sn.reason, "snoozed");
    assert_eq!(sn.next_transition_ms, Some(snooze));

    // DST spring-forward in America/New_York (2026-03-08 02:00 -> 03:00).
    let ny = chrono_tz::America::New_York;
    policy.snooze_until_ms = None;
    policy.schedules = vec![sched_rule("dst", "DST", &[7], "01:30", "04:00", "both")];
    let before_jump = ny.with_ymd_and_hms(2026, 3, 8, 1, 45, 0).unwrap();
    let dst_ev = evaluate_schedule(&policy, before_jump, PerceptionChannel::Audio);
    assert!(dst_ev.active);
    assert_eq!(
        dst_ev.next_transition_ms,
        Some(ny.with_ymd_and_hms(2026, 3, 8, 4, 0, 0).unwrap().to_utc().timestamp_millis())
    );
}

#[test]
fn watchlist_and_hard_denylist_cannot_be_bypassed() {
    let presets = window_watch_presets();
    assert_eq!(presets.len(), 15);
    assert!(presets.iter().any(|p| p.label == "Word" && p.process_names.contains(&"WINWORD.EXE".into())));
    assert!(presets.iter().any(|p| p.label == "WPS 文字" && p.process_names.contains(&"wps.exe".into())));
    assert!(presets.iter().any(|p| p.label == "Obsidian"));

    let mut policy = PerceptionPolicy::default();
    policy.watchlist_enabled = true;
    policy.watchlist = vec![
        WindowWatchRule {
            id: "bypass".into(),
            label: "TryBypass".into(),
            enabled: true,
            process_names: vec!["1password.exe".into(), "memoweave-desktop.exe".into()],
            title_include: vec![],
            title_exclude: vec![],
            capture_text: true,
            capture_images: true,
            auto_project_id: None,
        },
        WindowWatchRule {
            id: "word".into(),
            label: "Word项目".into(),
            enabled: true,
            process_names: vec!["winword.exe".into()],
            title_include: vec!["阿波罗".into()],
            title_exclude: vec!["草稿".into()],
            capture_text: true,
            capture_images: true,
            auto_project_id: Some("proj-apollo".into()),
        },
    ];
    policy.denied_process_names.push("telegram.exe".into());
    policy.denied_title_keywords.push("机密薪资".into());

    for proc in HARD_DENIED_PROCESSES {
        assert!(match_window_rule(&policy, proc, "Normal").is_none(), "{proc}");
    }
    for kw in HARD_DENIED_TITLE_KEYWORDS {
        assert!(
            match_window_rule(&policy, "WINWORD.EXE", &format!("阿波罗 {kw}")).is_none(),
            "{kw}"
        );
    }
    assert!(match_window_rule(&policy, "C:\\Office\\WINWORD.EXE", "阿波罗 机密薪资").is_none());
    assert!(match_window_rule(&policy, "WINWORD.EXE", "阿波罗 草稿.docx").is_none());
    assert!(match_window_rule(&policy, "WINWORD.EXE", "其他文档.docx").is_none());

    let m = match_window_rule(&policy, "C:\\Office\\WINWORD.EXE", "阿波罗 方案.docx").unwrap();
    assert_eq!(m.rule_id, "word");
    assert_eq!(m.auto_project_id.as_deref(), Some("proj-apollo"));

    policy.watchlist_mode = "all_except_denied".into();
    assert!(match_window_rule(&policy, "notepad.exe", "notes.txt").is_some());
    assert!(match_window_rule(&policy, "Telegram.exe", "chat").is_none());
    assert!(match_window_rule(&policy, "KeePassXC.exe", "vault").is_none());
}

#[test]
fn keyframe_sandbox_rejects_traversal_bad_magic_and_oversize() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("keyframes");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(dir.path().join("secret.png"), b"\x89PNG\r\n\x1a\nok").unwrap();
    std::fs::write(root.join("ok.png"), b"\x89PNG\r\n\x1a\n1234").unwrap();
    std::fs::write(root.join("ok.jpg"), [0xFF, 0xD8, 0xFF, 0xE0]).unwrap();
    std::fs::write(root.join("fake.png"), b"not a png").unwrap();
    std::fs::write(root.join("big.png"), vec![0u8; MAX_KEYFRAME_BYTES + 1]).unwrap();

    for bad in ["", ".", "..", "../secret.png", "sub/a.png", "sub\\a.png", "a\0.png", "fake.png", "big.png", "missing.png"] {
        assert!(validate_and_resolve_keyframe_path(&root, bad).is_err(), "{bad:?}");
    }
    let (_, mime_p, _) = validate_and_resolve_keyframe_path(&root, "ok.png").unwrap();
    assert_eq!(mime_p, "image/png");
    let (_, mime_j, _) = validate_and_resolve_keyframe_path(&root, "ok.jpg").unwrap();
    assert_eq!(mime_j, "image/jpeg");
}

#[test]
fn vad_framer_and_hallucination_and_hotwords() {
    let mut f = ProactiveVadFramer::new(500, 250, 1000, 2500);
    assert_eq!(f.push(1, 500, 0), VadEvent::Idle);
    assert_eq!(f.push(2, 500, 0), VadEvent::Idle); // replaces pre-roll (keeps 1 block = 500ms)
    assert_eq!(f.push(3, 500, 400), VadEvent::Recording); // triggers with pre-roll [2, 3]
    assert_eq!(f.push(4, 500, 0), VadEvent::Recording); // 500ms pause < 1000ms hangover
    assert_eq!(
        f.push(5, 500, 0),
        VadEvent::Flush { blocks: vec![2, 3, 4, 5], ended: true }
    );

    // Click shorter than min_speech_ms (250ms) is dropped on silence end.
    assert_eq!(f.push(10, 500, 100), VadEvent::Recording);
    assert_eq!(f.push(11, 500, 0), VadEvent::Recording);
    assert_eq!(f.push(12, 500, 0), VadEvent::Idle);

    // Continuous speech flushes at max_utterance_ms with ended=false.
    assert_eq!(f.push(20, 500, 500), VadEvent::Recording);
    assert_eq!(f.push(21, 500, 500), VadEvent::Recording);
    assert_eq!(f.push(22, 500, 500), VadEvent::Recording);
    assert_eq!(f.push(23, 500, 500), VadEvent::Recording);
    assert_eq!(
        f.push(24, 500, 500),
        VadEvent::Flush { blocks: vec![20, 21, 22, 23, 24], ended: false }
    );

    for junk in ["", "   ", "。，！？", "嗯", "嗯。", "谢谢观看", "Thanks for watching!", "【音乐】", "<|zh|><|NEUTRAL|>", "啊啊啊啊", "lalalala", "嗯啊嗯啊嗯啊"] {
        assert!(is_asr_hallucination(junk), "should drop {junk:?}");
    }
    for real in ["明天下午三点评审方案", "OK we ship v2", "请把预算表发给我", "2026"] {
        assert!(!is_asr_hallucination(real), "should keep {real:?}");
    }
    assert_eq!(
        apply_safe_hotword_casing("memoweave runs on k8s!", &["MemoWeave".into(), "K8s".into()]),
        "MemoWeave runs on K8s!"
    );
}

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}

fn tiny_png() -> Vec<u8> {
    let rgba = vec![55u8; 4 * 4 * 4];
    memoweave_capture_screen_windows::visual_utils::invert_region_png(
        &rgba,
        4,
        memoweave_capture_screen_windows::PixelRect {
            left: 0,
            top: 0,
            width: 4,
            height: 4,
        },
    )
    .unwrap()
}

#[test]
fn perception_ipc_coalescing_keyframes_and_auto_archive_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();

    // Presets & save policy & mobile_schedule filter.
    let DesktopView::WindowWatchPresets { presets } =
        ask(&root, DesktopAction::GetWindowWatchPresets {}).unwrap()
    else { panic!() };
    assert_eq!(presets.len(), 15);

    let DesktopView::PerceptionPolicy { mut policy } =
        ask(&root, DesktopAction::GetPerceptionPolicy {}).unwrap()
    else { panic!() };
    assert_eq!(policy.revision, 0);
    policy.schedule_enabled = true;
    policy.auto_archive_after_days = 10;
    policy.schedules = vec![
        sched_rule("a", "语音", &[1, 2, 3, 4, 5], "09:00", "18:00", "audio"),
        sched_rule("s", "仅窗口", &[1], "09:00", "18:00", "screen"),
        sched_rule("b", "全部", &[7], "22:00", "02:00", "both"),
    ];
    let DesktopView::PerceptionPolicy { policy: saved } = ask(
        &root,
        DesktopAction::SavePerceptionPolicy {
            expected_revision: Some(0),
            policy,
        },
    )
    .unwrap() else { panic!() };
    assert_eq!(saved.revision, 1);

    let mobile = root.perception_store_for_test().mobile_schedule_snapshot();
    assert_eq!(mobile.schedules.len(), 2);
    assert!(mobile.schedules.iter().all(|r| r.scope != "screen"));

    // Snooze & clear.
    let DesktopView::PerceptionPolicy { policy: snoozed } =
        ask(&root, DesktopAction::SnoozePerceptionToday {}).unwrap()
    else { panic!() };
    assert!(snoozed.snooze_until_ms.is_some());
    let DesktopView::PerceptionStatus { status } =
        ask(&root, DesktopAction::GetPerceptionStatus {}).unwrap()
    else { panic!() };
    assert_eq!(status.audio_state, "snoozed");
    assert_eq!(status.screen_state, "snoozed");
    assert!(!status.vision_ready);
    let DesktopView::PerceptionPolicy { policy: cleared } =
        ask(&root, DesktopAction::ClearPerceptionSnooze {}).unwrap()
    else { panic!() };
    assert_eq!(cleared.snooze_until_ms, None);

    // Audio coalescing (within 45s merges, >45s splits, hallucination dropped).
    let base = chrono::Utc::now().timestamp_millis();
    let coalescer = root.perception_coalescer_for_test();
    assert!(coalescer.record_audio_segment("麦克风", "谢谢观看", None, base).is_none());
    let a1 = coalescer.record_audio_segment("麦克风", "第一句话讨论排期", None, base).unwrap();
    let a2 = coalescer.record_audio_segment("麦克风", "第二句话确认负责人", None, base + 20_000).unwrap();
    let a3 = coalescer.record_audio_segment("麦克风", "第三句话间隔超过一分钟", None, base + 80_000).unwrap();
    assert_eq!(a1, a2);
    assert_ne!(a2, a3);

    // Screen coalescing + auto_project_id + dedup lines + keyframe + visual summary + analyze_image_now.
    let s1 = coalescer
        .record_screen_frame("powerpoint::Q4汇报", "PowerPoint", "Q4汇报", "标题\n营收 1200 万", Some("proj-q4"), None, base, false)
        .unwrap();
    let s2 = coalescer
        .record_screen_frame("powerpoint::Q4汇报", "PowerPoint", "Q4汇报", "营收 1200 万\n利润率 24%", Some("proj-q4"), None, base + 120_000, false)
        .unwrap();
    let s3 = coalescer
        .record_screen_frame("powerpoint::Q4汇报", "PowerPoint", "Q4汇报", "六分钟后新卡片", Some("proj-q4"), None, base + 480_000, false)
        .unwrap();
    assert_eq!(s1, s2);
    assert_ne!(s2, s3);

    let pstore = root.perception_store_for_test();
    let rel = pstore.save_keyframe_png(s1, &tiny_png()).unwrap();
    pstore.upsert_event_visual(&EventVisualRecord {
        event_id: s1.to_string(),
        keyframe_rel: Some(rel.clone()),
        visual_summary: Some("柱状图显示 Q4 营收增长 35%".into()),
        visual_model: Some("test-vlm".into()),
        visual_status: "done".into(),
        window_label: Some("PowerPoint".into()),
        updated_ms: base,
    }).unwrap();
    let DesktopView::EventKeyframe { keyframe } =
        ask(&root, DesktopAction::ReadEventKeyframe { event_id: s1 }).unwrap()
    else { panic!() };
    assert!(keyframe.data_url.starts_with("data:image/png;base64,"));

    let DesktopView::EventDetail { detail } =
        ask(&root, DesktopAction::EventDetail { event_id: s1 }).unwrap()
    else { panic!() };
    assert_eq!(detail.keyframe_path.as_deref(), Some(rel.as_str()));
    assert_eq!(detail.visual_status.as_deref(), Some("done"));
    assert!(detail.visual_summary.as_deref().unwrap().contains("35%"));

    let DesktopView::QuickSearchResults { results } = ask(
        &root,
        DesktopAction::QuickSearch {
            query: "营收增长 35%".into(),
            limit: Some(10),
        },
    )
    .unwrap() else { panic!() };
    assert!(results.events.iter().any(|e| e.id == s1));

    let DesktopView::EventImageAnalyzed { result: analyzed } =
        ask(&root, DesktopAction::AnalyzeEventImageNow { event_id: s1 }).unwrap()
    else { panic!() };
    assert_eq!(analyzed.visual_status, "skipped_no_vision");

    // Auto-archive: old unpinned archived, old pinned kept, recent kept, restorable.
    let old_ms = base - 20 * 86_400_000;
    let kb = root.kb_store_for_test();
    let old_id = EntityId::new();
    let pinned_id = EntityId::new();
    let mk_entry = |id: EntityId, tags: Vec<String>| crate::kb_store::StoredTimelineEntry {
        id,
        entry_type: "note".into(),
        source_type: "manual".into(),
        title: "旧记录".into(),
        body: "内容".into(),
        occurred_date: "2026-11-20".into(),
        occurred_time: "10:00".into(),
        occurred_ms: old_ms,
        tags,
        project_id: None,
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: Vec::new(),
        source_label: None,
        dedupe_key: None,
        created_ms: old_ms,
        updated_ms: old_ms,
        deleted: false,
    };
    kb.upsert_timeline_entry(&mk_entry(old_id, vec![])).unwrap();
    kb.upsert_timeline_entry(&mk_entry(pinned_id, vec!["置顶".into()])).unwrap();

    let DesktopView::AutoArchiveCompleted { result: arch } =
        ask(&root, DesktopAction::RunAutoArchiveNow {}).unwrap()
    else { panic!() };
    assert_eq!(arch.archived_count, 1);
    assert_eq!(arch.archive_bucket, AUTO_ARCHIVE_BUCKET);

    let archives = kb.list_archives().unwrap();
    assert!(archives.get(&("timeline".into(), old_id.to_string())).is_some_and(|a| a.archived));
    assert!(archives.get(&("timeline".into(), pinned_id.to_string())).is_none_or(|a| !a.archived));

    // Restore works cleanly.
    ask(
        &root,
        DesktopAction::KbUnarchiveItems {
            targets: vec![KbArchiveTarget {
                target_kind: "timeline".into(),
                target_id: old_id.to_string(),
            }],
        },
    )
    .unwrap();
    let archives2 = kb.list_archives().unwrap();
    assert!(archives2.get(&("timeline".into(), old_id.to_string())).is_none_or(|a| !a.archived));
}

#[test]
fn r24_phantom_window_filter_and_tool_step_metadata() {
    assert!(is_phantom_shell_window("NVIDIA Overlay.exe", "NVIDIA GeForce Overlay"));
    assert!(is_phantom_shell_window("explorer.exe", "Program Manager"));
    assert!(is_phantom_shell_window("foo.exe", "dummyLayeredWnd"));
    assert!(is_phantom_shell_window("TextInputHost.exe", "Windows 输入体验"));
    assert!(is_phantom_shell_window("app.exe", "Default IME"));
    assert!(!is_phantom_shell_window("notepad.exe", "灯塔计划.txt - 记事本"));
    assert!(!is_phantom_shell_window("Code.exe", "MemoWeave - Visual Studio Code"));
    assert!(!is_phantom_shell_window("memoweave-desktop.exe", "织记"));

    let mut turn = BuiltinTurn {
        id: RunId::new(),
        question: "感知验收".into(),
        answer: String::new(),
        state: "running".into(),
        citations: vec![],
        cross_modal_evidence: vec![],
        cross_modal_links: vec![],
        decision_evolutions: vec![],
        open_commitments: vec![],
        followups: vec![],
        tool_calls: 0,
        model_requests: 0,
        steps: vec![],
        failure: None,
        failure_detail: None,
        query_scope: None,
        can_record_preparation_exception: false,
    };
    let step_id = RunId::new();
    crate::pi_progress::started(&mut turn, step_id, "memory_search", Some("感知验收"));
    assert_eq!(turn.steps[0].query.as_deref(), Some("感知验收"));
    assert_eq!(turn.steps[0].summary.as_deref(), Some("查询工作记忆：“感知验收”"));
    crate::pi_progress::completed(
        &mut turn,
        step_id,
        &serde_json::json!({"hits": [{"a": 1}], "context": {"kb_nodes": [{"id": "n1"}]}}),
    );
    assert_eq!(turn.steps[0].hit_count, Some(2));
    assert_eq!(turn.steps[0].summary.as_deref(), Some("查询工作记忆：“感知验收” · 命中 2 条"));
}

#[test]
fn r24_mobile_voice_visual_summary_auto_project_and_snoozed_vad() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    ask(&root, DesktopAction::SetMemorySettings {
        enabled: true,
        expected_policy: settings.policy_revision,
    }).unwrap();

    // R24-U2-01 + R24-U2-10: mobile audio coalescing, voice kind, filters, extra_source_refs.
    let base = chrono::Utc::now().timestamp_millis();
    let coalescer = root.perception_coalescer_for_test();
    let kb = root.kb_store_for_test();
    let sr1 = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let sr2 = SourceRef {
        device_id: sr1.device_id,
        stream_id: sr1.stream_id,
        sequence: 2,
    };
    let m1 = coalescer
        .record_mobile_audio_segment("手机麦克风", "今天手机同步第一段语音", Some(sr1), base)
        .unwrap();
    let d1 = coalescer
        .record_audio_segment("本机麦克风", "电脑麦克风独立段", None, base + 5_000)
        .unwrap();
    let m2 = coalescer
        .record_mobile_audio_segment("手机麦克风", "紧接着第二段语音", Some(sr2), base + 20_000)
        .unwrap();
    assert_eq!(m1, m2);
    assert_ne!(m1, d1);
    let stored_m = kb.get_timeline_entry(m1).unwrap().unwrap();
    assert_eq!(stored_m.entry_type, "voice");
    assert_eq!(stored_m.source_type, "mobile");
    assert_eq!(stored_m.all_source_refs().len(), 2);

    for src in ["mobile", "audio"] {
        let DesktopView::KbTimeline { snapshot } = ask(
            &root,
            DesktopAction::KbQueryTimeline {
                query: KbTimelineQuery {
                    source_types: vec![src.into()],
                    ..Default::default()
                },
            },
        ).unwrap() else { panic!() };
        assert!(snapshot.items.iter().any(|i| i.id == m1), "missing in filter {src}");
    }
    // R24-U1-04 + R24-U1-13 + R24-U1-07: visual_summary not duplicated, title dedup, auto-project edge & entities.
    let proj_id = "kb-project:r24-accept";
    kb.upsert_node(&crate::kb_store::StoredKbNode {
        id: proj_id.into(),
        kind: "project".into(),
        title: "感知验收项目".into(),
        summary: String::new(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: base,
        updated_ms: base,
        deleted: false,
    }).unwrap();
    let sid = coalescer
        .record_screen_frame(
            "demo::灯塔计划",
            "灯塔计划 · 可见窗口",
            "灯塔计划",
            "灯塔计划Q4营收报告丨负责人：林知微|预算：120万元",
            Some(proj_id),
            None,
            base,
            false,
        )
        .unwrap();
    let pstore = root.perception_store_for_test();
    pstore.upsert_event_visual(&EventVisualRecord {
        event_id: sid.to_string(),
        keyframe_rel: Some("k.png".into()),
        visual_summary: Some("绿色向上箭头指向 120 万元营收。".into()),
        visual_model: Some("vlm".into()),
        visual_status: "done".into(),
        window_label: Some("灯塔计划".into()),
        updated_ms: base,
    }).unwrap();
    coalescer.append_visual_summary(sid, "绿色向上箭头指向 120 万元营收。");
    let stored_s = kb.get_timeline_entry(sid).unwrap().unwrap();
    assert!(!stored_s.body.contains("[画面摘要]"));
    assert!(stored_s.body.starts_with("来源依据：灯塔计划 · 可见窗口 · 20"));
    assert!(!stored_s.body.contains("灯塔计划 · 可见窗口 · 灯塔计划"));

    let DesktopView::KbTimeline { snapshot } = ask(
        &root,
        DesktopAction::KbQueryTimeline {
            query: KbTimelineQuery { query: Some("绿色向上箭头".into()), ..Default::default() },
        },
    ).unwrap() else { panic!() };
    assert!(snapshot.items.iter().any(|i| i.id == sid));
    let proj_after = kb.get_node(proj_id).unwrap().unwrap();
    assert!(proj_after.evidence_ids.iter().any(|e| e == &sid.to_string()));
    let expected_person = crate::desktop_root::people::stable_unconfirmed_person_id("林知微", None);
    assert!(stored_s.person_ids.contains(&expected_person));
    assert!(kb.get_node(&expected_person).unwrap().is_some());
    let DesktopView::KbGraph { snapshot: g } = ask(
        &root,
        DesktopAction::KbListGraph { query: KbGraphQuery::default() },
    ).unwrap() else { panic!() };
    assert!(g.edges.iter().any(|e| e.to == proj_id || e.from == proj_id));
    assert!(ask(&root, DesktopAction::ReadGraphNode {
        event: None,
        after: None,
        node: proj_id.into(),
        focus: None,
    }).is_ok());

    // R24-U1-08 + R24-U2-02: arming proactive VAD while snoozed succeeds with 0 audio.
    ask(&root, DesktopAction::SnoozePerceptionToday {}).unwrap();
    let DesktopView::MemorySettings { settings: s2 } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    let DesktopView::AudioCaptureStatus { proactive_enabled, proactive_phase, inputs, .. } =
        ask(&root, DesktopAction::SetProactiveAudio {
            enabled: true,
            preferred_label: None,
            expected_policy: s2.policy_revision,
        }).unwrap()
    else { panic!() };
    assert!(proactive_enabled);
    assert_eq!(proactive_phase, "snoozed");
    assert!(inputs.is_empty());

    // R24-U2-03: per-channel next_transition_ms stays separate for screen-only rule.
    let DesktopView::PerceptionPolicy { policy: p0 } =
        ask(&root, DesktopAction::ClearPerceptionSnooze {}).unwrap()
    else { panic!() };
    let mut p1 = p0;
    p1.schedule_enabled = true;
    p1.schedules = vec![sched_rule("scr-only", "仅窗口", &[1, 2, 3, 4, 5, 6, 7], "10:00", "11:00", "screen")];
    ask(&root, DesktopAction::SavePerceptionPolicy { expected_revision: Some(p1.revision), policy: p1 }).unwrap();
    let DesktopView::PerceptionStatus { status: st } =
        ask(&root, DesktopAction::GetPerceptionStatus {}).unwrap()
    else { panic!() };
    assert!(st.screen_next_transition_ms.is_some());
    assert_ne!(st.audio_next_transition_ms, st.screen_next_transition_ms);

    // R24-U2-10: WorkUnderstandingStatus exposes memory_enabled = true when memory is on.
    let DesktopView::WorkUnderstandingStatus { memory_enabled, .. } =
        ask(&root, DesktopAction::GetWorkUnderstandingStatus {}).unwrap()
    else { panic!() };
    assert!(memory_enabled);
}

#[test]
fn stop_auto_and_repeat_stop_do_not_bump_policy_epoch_or_emit_faults() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let snap = root.profile().policy().snapshot().unwrap();
    let grant_id = GrantId::new();
    let mut grants = snap.grants;
    grants.push(memoweave_policy::Grant {
        id: grant_id,
        permission: memoweave_policy::Permission::Perception,
        resources: std::collections::BTreeSet::from([memoweave_policy::Resource {
            channel: memoweave_policy::Channel::Window,
            id: "test-window".into(),
        }]),
        purposes: std::collections::BTreeSet::from(["work_memory".into()]),
        use_scope: memoweave_policy::UseScope::LongTerm,
        external_providers: std::collections::BTreeSet::new(),
        expires_at: None,
        revoked: false,
    });
    root.profile()
        .policy()
        .replace_grants(snap.epochs.policy, grants, "test-auto-screen")
        .unwrap();

    root.screen_for_test().arm_auto_window_for_test("灯塔计划-Light", grant_id);
    assert!(root.screen_for_test().stop_auto());
    let epoch_after_first = root.profile().policy().cache_stamp().unwrap().epochs.policy;

    // Repeated ticks (simulating 1.5s PerceptionWatcher::tick) must be no-ops and NOT bump policy epoch!
    for _ in 0..5 {
        assert!(!root.screen_for_test().stop_auto());
    }
    let _ = root.screen_for_test().stop();
    let _ = root.screen_for_test().stop();
    let epoch_after_repeats = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    assert_eq!(epoch_after_first, epoch_after_repeats);
    assert!(root.screen_for_test().is_auto_stopped_or_idle());
}

#[test]
fn hotword_policy_defaults_and_preview_ipc_include_kb_confirmed_names() {
    // Legacy PCP/1 payload JSON without the 3 new fields must deserialize with true defaults.
    let legacy: PerceptionPolicy = serde_json::from_str(r#"{"hotwords":["Q4"]}"#).unwrap();
    assert!(legacy.hotword_correction_enabled);
    assert!(legacy.hotword_use_kb_names);
    assert!(legacy.hotword_fuzzy_pinyin);

    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();
    let policy_rev = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    // Confirm a person (mem_entities) & create an active project (kbg_nodes) + an unverified person.
    ask(
        &root,
        DesktopAction::ConfirmPersonCandidate {
            name: "林知微".into(),
            identity: None,
            project_role: None,
            aliases: vec![],
            expected_policy: Some(policy_rev),
        },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "灯塔计划".into(),
                summary: String::new(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    )
    .unwrap();

    let DesktopView::HotwordCorrectionPreview { preview } = ask(
        &root,
        DesktopAction::PreviewHotwordCorrection {
            text: "请林芝威确认PU4的灯他计划".into(),
            hotwords: Some(vec!["PU4=>Q4".into()]),
            hotword_use_kb_names: Some(true),
            hotword_fuzzy_pinyin: Some(true),
        },
    )
    .unwrap() else { panic!() };
    assert!(preview.changed);
    assert_eq!(preview.text, "请林知微确认Q4的灯塔计划");
    assert_eq!(preview.kb_term_count, 2);

    let DesktopView::HotwordCorrectionPreview { preview: no_kb } = ask(
        &root,
        DesktopAction::PreviewHotwordCorrection {
            text: "请林芝威确认".into(),
            hotwords: Some(vec![]),
            hotword_use_kb_names: Some(false),
            hotword_fuzzy_pinyin: Some(true),
        },
    )
    .unwrap() else { panic!() };
    assert!(!no_kb.changed);
    assert_eq!(no_kb.kb_term_count, 0);
}


#[test]
fn r31_edit_hotword_suggestions_and_one_click_speaker_claim_e2e() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    ask(&root, DesktopAction::SetMemorySettings {
        enabled: true,
        expected_policy: settings.policy_revision,
    }).unwrap();

    // 1. Edit a KB node title ("林芝威" -> "林知微") and timeline entry ("星云检索" -> "星云检索引擎")
    let DesktopView::KbNodeSaved { node } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "person".into(), title: "林芝威".into(), summary: "项目评审人".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }).unwrap() else { panic!() };
    ask(&root, DesktopAction::KbUpdateNode {
        input: KbUpdateNodeInput {
            node_id: node.id, kind: None, title: Some("林知微".into()), summary: None,
            tags: None, aliases: None, project_id: None, role: None, identity: None, verified: None,
        },
    }).unwrap();

    let DesktopView::KbTimelineEntrySaved { entry } = ask(&root, DesktopAction::KbCreateTimelineEntry {
        input: KbCreateTimelineEntryInput {
            entry_type: "note".into(), title: "星云检索".into(), body: "讨论技术路线".into(),
            occurred_date: "2026-12-19".into(), occurred_time: "14:00".into(),
            tags: vec![], project_id: None, person_ids: vec![], todo_status: None,
        },
    }).unwrap() else { panic!() };
    ask(&root, DesktopAction::KbUpdateTimelineEntry {
        input: KbUpdateTimelineEntryInput {
            entry_id: entry.id, entry_type: None, title: Some("星云检索引擎".into()), body: None,
            occurred_date: None, occurred_time: None, tags: None, project_id: None, person_ids: None, todo_status: None,
        },
    }).unwrap();

    let DesktopView::HotwordSuggestions { suggestions } =
        ask(&root, DesktopAction::ListHotwordSuggestions {}).unwrap()
    else { panic!() };
    let alias_sug = suggestions.iter().find(|s| s.entry == "林芝威 => 林知微").expect("alias suggestion");
    let term_sug = suggestions.iter().find(|s| s.entry == "星云检索引擎").expect("term suggestion");

    let DesktopView::HotwordSuggestionUpdated { suggestion: acc, policy, pending_count } =
        ask(&root, DesktopAction::AcceptHotwordSuggestion { id: alias_sug.id.clone() }).unwrap()
    else { panic!() };
    assert_eq!(acc.status, "accepted");
    assert!(policy.hotwords.iter().any(|w| w == "林芝威 => 林知微"));
    assert!(policy.hotwords_revision >= 1);
    assert_eq!(pending_count, 1);

    let DesktopView::HotwordSuggestionUpdated { suggestion: dis, pending_count: rem, .. } =
        ask(&root, DesktopAction::DismissHotwordSuggestion { id: term_sug.id.clone() }).unwrap()
    else { panic!() };
    assert_eq!(dis.status, "dismissed");
    assert_eq!(rem, 0);
}


#[test]
fn r31_speaker_claim_updates_cluster_and_creates_person_node() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    ask(&root, DesktopAction::SetMemorySettings {
        enabled: true,
        expected_policy: settings.policy_revision,
    }).unwrap();

    let src = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let src_key = src.idempotency_key();
    let ts = chrono::Utc::now().timestamp_millis();
    root.kb_store_for_test().upsert_speaker_segment(&crate::kb_perception_store::StoredSpeakerSegment {
        source_id: src_key.clone(),
        unit_index: 0,
        speaker_cluster_id: "spk-20261219-1".into(),
        cluster_label: "说话人 A".into(),
        track_role: None,
        meeting_app: None,
        updated_ms: ts,
    }).unwrap();
    root.kb_store_for_test().upsert_speaker_segment(&crate::kb_perception_store::StoredSpeakerSegment {
        source_id: src_key.clone(),
        unit_index: 1,
        speaker_cluster_id: "spk-20261219-1".into(),
        cluster_label: "说话人 A".into(),
        track_role: None,
        meeting_app: None,
        updated_ms: ts,
    }).unwrap();

    // Before claim: resolves to cluster label "说话人 A", unclaimed
    let before = crate::speaker_voice::cluster::resolve_unit_speaker(
        Some(root.kb_store_for_test().as_ref()),
        &src_key,
        0,
        true,
        None,
        false,
        &crate::meeting_dual_track::AudioTrackContext::default(),
    );
    assert_eq!(before.speaker_label.as_deref(), Some("说话人 A"));
    assert_eq!(before.speaker_claimed, Some(false));

    // 1-Click claim updates both units in cluster and ensures person exists
    let DesktopView::AudioSpeakerClaimed {
        source_id,
        updated_units,
        speaker_label,
        person_id,
        enrolled_voiceprint,
    } = ask(&root, DesktopAction::ClaimAudioSpeaker {
        source_id: src_key.clone(),
        unit_index: Some(0),
        speaker_cluster_id: Some("spk-20261219-1".into()),
        person_name: "陈明".into(),
        person_id: None,
        enroll_voiceprint: Some(false),
    }).unwrap() else { panic!() };
    assert_eq!(source_id, src_key);
    assert_eq!(updated_units, 2);
    assert_eq!(speaker_label, "陈明");
    assert!(!person_id.is_empty());
    assert!(!enrolled_voiceprint);

    let after = crate::speaker_voice::cluster::resolve_unit_speaker(
        Some(root.kb_store_for_test().as_ref()),
        &src_key,
        1,
        true,
        None,
        false,
        &crate::meeting_dual_track::AudioTrackContext::default(),
    );
    assert_eq!(after.speaker_label.as_deref(), Some("陈明"));
    assert_eq!(after.speaker_claimed, Some(true));
}

#[test]
fn r31_02_claim_audio_speaker_populates_kb_event_detail_actor() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    ask(&root, DesktopAction::SetMemorySettings {
        enabled: true,
        expected_policy: settings.policy_revision,
    }).unwrap();

    let src = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 7,
    };
    let src_key = src.idempotency_key();
    let ts = chrono::Utc::now().timestamp_millis();
    let entry_id = root
        .perception_coalescer_for_test()
        .record_audio_segment("会议麦克风", "林知微同步灯塔计划进度", Some(src.clone()), ts)
        .unwrap();

    // Before claiming any speaker, actor is None.
    let DesktopView::EventDetail { detail: before } =
        ask(&root, DesktopAction::EventDetail { event_id: entry_id }).unwrap()
    else { panic!() };
    assert!(before.actor.is_none());

    // Claim speaker 0 as "林知微" -> EventDetail.actor becomes Some("林知微").
    ask(&root, DesktopAction::ClaimAudioSpeaker {
        source_id: src_key.clone(),
        unit_index: Some(0),
        speaker_cluster_id: Some("spk-r31-1".into()),
        person_name: "林知微".into(),
        person_id: None,
        enroll_voiceprint: Some(false),
    }).unwrap();
    let DesktopView::EventDetail { detail: after_one } =
        ask(&root, DesktopAction::EventDetail { event_id: entry_id }).unwrap()
    else { panic!() };
    assert_eq!(after_one.actor.as_ref().map(|a| a.name.as_str()), Some("林知微"));

    // Claiming second speaker "何志远" deduplicates and joins with "、".
    ask(&root, DesktopAction::ClaimAudioSpeaker {
        source_id: src_key.clone(),
        unit_index: Some(1),
        speaker_cluster_id: Some("spk-r31-2".into()),
        person_name: "何志远".into(),
        person_id: None,
        enroll_voiceprint: Some(false),
    }).unwrap();
    let DesktopView::EventDetail { detail: after_two } =
        ask(&root, DesktopAction::EventDetail { event_id: entry_id }).unwrap()
    else { panic!() };
    assert_eq!(
        after_two.actor.as_ref().map(|a| a.name.as_str()),
        Some("林知微、何志远")
    );
}

#[test]
fn fn_p3_6_filters_conversational_prefixes_in_topic_extraction() {
    use crate::perception_coalescer::extract_budget_and_project_terms;

    let (_, t1) = extract_budget_and_project_terms("请记录项目代号北极星发布延期到周五");
    assert!(
        !t1.iter().any(|t| t.contains("请记录")),
        "FN P3-6: conversational command prefix must NEVER produce 主题 · 请记录项目: {t1:?}"
    );

    for cmd in [
        "请帮我查看项目进展",
        "帮我记一下项目排期",
        "记录一下项目风险",
        "记一下计划安排",
        "新建一个项目",
        "创建一个计划",
        "提醒我汇总项目",
        "请问关于项目交付",
        "请查项目预算",
    ] {
        let (_, topics) = extract_budget_and_project_terms(cmd);
        assert!(
            topics.is_empty(),
            "conversational prompt '{cmd}' must not produce bogus topics, got: {topics:?}"
        );
    }

    let (_, t_clean) = extract_budget_and_project_terms("请记录北极星项目发布延期到周五");
    assert_eq!(
        t_clean,
        vec!["北极星项目".to_owned()],
        "real project name after conversational prefix should strip command prefix cleanly"
    );

    let (facts, t_real) =
        extract_budget_and_project_terms("灯塔计划Q4营收报告丨负责人：林知微|预算：120万元");
    assert_eq!(t_real, vec!["灯塔计划".to_owned()]);
    assert_eq!(facts, vec!["预算：120万元".to_owned()]);
}
