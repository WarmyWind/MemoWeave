//! Unit and integration tests for voice bookmarks, project reassignment, and mobile bookmark correlation.
    use super::*;
    use crate::kb_store::StoredTimelineEntry;
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    fn open_enabled_root() -> (tempfile::TempDir, std::sync::Arc<DesktopRoot>) {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();
        (dir, root)
    }

    #[test]
    fn voice_bookmarks_crud_and_auto_attach_to_recent_audio_entry() {
        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let ts = now_ms();
        let audio_eid = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: audio_eid,
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "周会语音记录".into(),
            body: "讨论Q4交付节奏".into(),
            occurred_date: "2026-12-20".into(),
            occurred_time: "15:00".into(),
            occurred_ms: ts,
            tags: vec!["语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: Some("麦克风".into()),
            dedupe_key: None,
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        // Add bookmark without explicit source_id/timeline_entry_id -> auto-attaches to most recent audio entry!
        let DesktopView::VoiceBookmark { bookmark: b1 } = ask(
            &root,
            DesktopAction::AddVoiceBookmark {
                source_id: None,
                timeline_entry_id: None,
                offset_ms: Some(12_500),
                label: Some("下周五前完成压测".into()),
                category: Some("action".into()),
                note: Some("需提前准备测试数据".into()),
            },
        )
        .unwrap()
        else {
            panic!("expected VoiceBookmark");
        };
        assert_eq!(b1.timeline_entry_id.as_deref(), Some(audio_eid.to_string().as_str()));
        assert_eq!(b1.offset_ms, 12_500);
        assert_eq!(b1.category, "action");
        assert_eq!(b1.label, "下周五前完成压测");

        // Add a second explicit bookmark with default label
        let DesktopView::VoiceBookmark { bookmark: b2 } = ask(
            &root,
            DesktopAction::AddVoiceBookmark {
                source_id: Some("src-meeting-1".into()),
                timeline_entry_id: Some(audio_eid.to_string()),
                offset_ms: Some(45_000),
                label: None,
                category: Some("decision".into()),
                note: None,
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(b2.label, "关键决策");

        // List filtered by timeline_entry_id
        let DesktopView::VoiceBookmarks { bookmarks } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(audio_eid.to_string()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(bookmarks.len(), 2);

        // Delete first bookmark
        let DesktopView::VoiceBookmarks { bookmarks: after } = ask(
            &root,
            DesktopAction::DeleteVoiceBookmark { id: b1.id.clone() },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, b2.id);
    }

    #[test]
    fn reassign_audio_project_links_creates_and_clears_to_standalone_cleanly() {
        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let ts = now_ms();

        kb.upsert_node(&StoredKbNode {
            id: "proj-alpha".into(),
            kind: "project".into(),
            title: "阿尔法交付专项".into(),
            summary: "一期交付".into(),
            tags: vec!["推进项目".into()],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        let audio_eid = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: audio_eid,
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "语音讨论 · 交付进度".into(),
            body: "确认本周节点".into(),
            occurred_date: "2026-12-20".into(),
            occurred_time: "16:00".into(),
            occurred_ms: ts,
            tags: vec!["语音".into(), "独立存档".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: Some("麦克风".into()),
            dedupe_key: None,
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        // 1. Assign to existing project `proj-alpha`
        let DesktopView::KbBatchMutation {
            project_id,
            project_title,
            ..
        } = ask(
            &root,
            DesktopAction::ReassignAudioProject {
                timeline_entry_id: audio_eid.to_string(),
                project_id: Some("proj-alpha".into()),
                new_project_title: None,
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(project_id.as_deref(), Some("proj-alpha"));
        assert_eq!(project_title.as_deref(), Some("阿尔法交付专项"));
        let e1 = kb.get_timeline_entry(audio_eid).unwrap().unwrap();
        assert_eq!(e1.project_id.as_deref(), Some("proj-alpha"));
        assert!(!e1.tags.iter().any(|t| t == "独立存档"));
        assert!(kb
            .list_edges(false)
            .unwrap()
            .iter()
            .any(|e| e.from_id == format!("timeline:{audio_eid}") && e.to_id == "proj-alpha" && e.relation == "belongs_to"));

        // 2. Reassign to a newly created project
        let DesktopView::KbBatchMutation {
            project_id: new_pid,
            project_title: new_title,
            ..
        } = ask(
            &root,
            DesktopAction::ReassignAudioProject {
                timeline_entry_id: audio_eid.to_string(),
                project_id: None,
                new_project_title: Some("贝塔扩容计划".into()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        let new_pid = new_pid.expect("new project id");
        assert_eq!(new_title.as_deref(), Some("贝塔扩容计划"));
        let edges_after = kb.list_edges(false).unwrap();
        assert!(
            !edges_after.iter().any(|e| e.from_id == format!("timeline:{audio_eid}") && e.to_id == "proj-alpha"),
            "old belongs_to edge must be removed"
        );
        assert!(edges_after
            .iter()
            .any(|e| e.from_id == format!("timeline:{audio_eid}") && e.to_id == new_pid && e.relation == "belongs_to"));

        // 3. Clear to 独立存档 (both None)
        let DesktopView::KbBatchMutation {
            project_id: cleared_pid,
            ..
        } = ask(
            &root,
            DesktopAction::ReassignAudioProject {
                timeline_entry_id: audio_eid.to_string(),
                project_id: None,
                new_project_title: None,
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert!(cleared_pid.is_none());
        let e3 = kb.get_timeline_entry(audio_eid).unwrap().unwrap();
        assert!(e3.project_id.is_none());
        assert!(e3.tags.iter().any(|t| t == "独立存档"));
    }

    #[test]
    fn fn_r57_offline_bookmark_never_misattaches_to_earlier_recording_and_attaches_when_target_audio_transcribes() {
        use memoweave_domain::{DeviceId, SourceRef, StreamId};

        let (_dir, root) = open_enabled_root();
        let device = DeviceId::new();

        // Exact 56-FN P1-1 timestamps in Asia/Shanghai:
        // - Online recording #1 at 2026-12-23 15:51:56
        // - Offline recording #2 at 2026-12-23 15:54:09
        // - Early offline bookmark arrives on LAN reconnect BEFORE #2 finishes SenseVoice transcription:
        //   created_at_ms = 2026-12-23 15:54:13, offset_ms = 6_000 (00:06)
        let t_rec1 = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 15, 51, 56)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let t_bm1 = t_rec1 + 5_000; // 15:52:01, offset 5s -> belongs strictly to 15:51 recording
        let t_rec2 = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 15, 54, 9)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let t_bm2_offline = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 15, 54, 13)
            .unwrap()
            .to_utc()
            .timestamp_millis();

        // 1. 15:51:56 online recording transcribes and gets its own 15:51 bookmark
        let src1 = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let seg1 = root
            .perception_coalescer_for_test()
            .record_mobile_audio_segment_detailed(
                "手机麦克风",
                "第一段在线会议记录：确认春雷专项节点",
                Some(src1.clone()),
                t_rec1,
            )
            .expect("recording 1");

        let bm1 = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-1551-online"),
                t_bm1,
                5_000,
                None,
                Some("decision"),
                Some("15:51节点决策"),
                Some("第一段自身标记"),
            )
            .unwrap();
        assert_eq!(
            bm1.timeline_entry_id.as_deref(),
            Some(seg1.entry_id.to_string().as_str()),
            "15:51 bookmark must attach immediately to 15:51 recording"
        );
        assert_eq!(
            bm1.source_id.as_deref(),
            Some(src1.idempotency_key().as_str())
        );

        // 2. Offline reconnect race: 15:54:13 (offset=6s) offline bookmark arrives 1s BEFORE 15:54:09 audio transcribes!
        //    MUST NOT mis-attach to the unrelated 15:51:56 recording (+137s away)!
        let bm2_early = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-1554-offline"),
                t_bm2_offline,
                6_000,
                None,
                Some("highlight"),
                Some("00:06离线重点"),
                Some("断网补传重点标记"),
            )
            .unwrap();
        assert!(
            bm2_early.timeline_entry_id.is_none(),
            "early 15:54:13 offline bookmark must stay pending and NEVER glue onto unrelated 15:51 recording: {bm2_early:?}"
        );
        assert_eq!(
            bm2_early.source_id.as_deref(),
            Some(format!("mobile-bm-pending:{t_bm2_offline}").as_str())
        );

        // Verify 15:51 recording still has ONLY its own single 15:51 bookmark
        let DesktopView::VoiceBookmarks { bookmarks: rec1_bms_before } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(seg1.entry_id.to_string()),
            },
        )
        .unwrap()
        else {
            panic!("expected VoiceBookmarks");
        };
        assert_eq!(rec1_bms_before.len(), 1);
        assert_eq!(rec1_bms_before[0].id, bm1.id);

        // 3. 15:54:09 offline audio finishes SenseVoice transcription and triggers deferred attachment!
        let src2 = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 2,
        };
        let seg2 = root
            .perception_coalescer_for_test()
            .record_mobile_audio_segment_detailed(
                "手机麦克风",
                "第二段离线补传记录：预算审批表已归档",
                Some(src2.clone()),
                t_rec2,
            )
            .expect("recording 2");
        assert_ne!(seg1.entry_id, seg2.entry_id);

        let attached = attach_pending_mobile_bookmarks(
            root.kb_store_for_test(),
            seg2.entry_id,
            &src2.idempotency_key(),
            t_rec2,
        )
        .unwrap();
        assert_eq!(attached, 1, "15:54 pending bookmark must attach to 15:54 recording");

        // 4. Final assertions:
        //    - 15:51 keeps ONLY its own 15:51 bookmark (len == 1)
        //    - 15:54 receives the 00:06 bookmark (len == 1)
        let DesktopView::VoiceBookmarks { bookmarks: rec1_bms } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(seg1.entry_id.to_string()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(rec1_bms.len(), 1, "15:51 recording must keep strictly its own bookmark");
        assert_eq!(rec1_bms[0].id, bm1.id);
        assert_eq!(rec1_bms[0].offset_ms, 5_000);

        let DesktopView::VoiceBookmarks { bookmarks: rec2_bms } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(seg2.entry_id.to_string()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(rec2_bms.len(), 1, "15:54 recording must receive the 00:06 offline bookmark");
        assert_eq!(rec2_bms[0].id, bm2_early.id);
        assert_eq!(rec2_bms[0].offset_ms, 6_000);
        assert_eq!(
            rec2_bms[0].source_id.as_deref(),
            Some(src2.idempotency_key().as_str())
        );

        // 5. Explicit recording_started_ms mismatch guard: a bookmark with explicit recording_started_ms
        //    far from 15:54:09 must NOT attach to 15:54:09 even if created_at_ms is close!
        let bm_explicit_other = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-explicit-other-start"),
                t_rec2 + 10_000,
                0,
                Some(t_rec2 - 120_000),
                Some("question"),
                Some("其他会话标记"),
                None,
            )
            .unwrap();
        assert!(
            bm_explicit_other.timeline_entry_id.is_none(),
            "bookmark whose explicit recording_started_ms is >60s away must stay pending"
        );
    }

    #[test]
    fn p2_07_many_old_pending_orphans_never_starve_new_bookmark_and_expire_after_7_days() {
        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let now = now_ms();
        let eight_days_ago = now - 8 * 24 * 3_600_000;
        let two_hours_ago = now - 2 * 3_600_000;

        // Seed 260 older pending orphans (220 expired >7d ago + 40 within 12h window) BEFORE the fresh bookmark.
        kb.commit_kbg("seed_orphans", &now, |tx| {
            for i in 0..260i64 {
                let ts = if i < 220 {
                    eight_days_ago - i * 1_000
                } else {
                    two_hours_ago - (i - 220) * 60_000
                };
                tx.execute(
                    "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
                     VALUES(?1,?2,NULL,1000,'孤立标记','highlight','',?3)",
                    rusqlite::params![
                        format!("mob-bm-orphan-{i}"),
                        format!("{MOBILE_PENDING_SOURCE_PREFIX}{ts}"),
                        ts,
                    ],
                )?;
            }
            Ok(serde_json::json!({"seeded": 260}))
        })
        .unwrap();

        // Insert a brand-new pending bookmark for a recording happening right now.
        let rec_ts = now;
        let bm_ts = rec_ts + 8_000;
        let fresh = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-fresh-after-260-orphans"),
                bm_ts,
                8_000,
                Some(rec_ts),
                Some("decision"),
                Some("最新重点"),
                None,
            )
            .unwrap();
        assert!(fresh.timeline_entry_id.is_none());

        let entry_id = EntityId::new();
        let attached = attach_pending_mobile_bookmarks(kb, entry_id, "src-live-audio", rec_ts).unwrap();
        assert_eq!(
            attached, 1,
            "260 older orphans must never starve attachment of a new pending bookmark"
        );

        let attached_item = get_bookmark_by_id(kb, &fresh.id).unwrap().unwrap();
        assert_eq!(
            attached_item.timeline_entry_id.as_deref(),
            Some(entry_id.to_string().as_str())
        );
        assert_eq!(attached_item.source_id.as_deref(), Some("src-live-audio"));

        // All 220 expired (>7 days old) orphans must be automatically purged, while the 40 recent ones stay.
        let remaining_pending: i64 = kb
            .storage_reader()
            .query(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM kbg_audio_bookmarks
                     WHERE timeline_entry_id IS NULL
                       AND source_id LIKE 'mobile-bm-pending:%'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
        assert_eq!(
            remaining_pending, 40,
            "expired >7d orphans must be deleted while recent pending bookmarks remain"
        );
    }

    #[test]
    fn p2_07_parse_last_hms_line_ms_resolves_non_utc8_timezones_and_midnight_rollover() {
        let ny_tz = chrono::FixedOffset::west_opt(5 * 3600).unwrap(); // UTC-5 (America/New_York)
        let berlin_tz = chrono::FixedOffset::east_opt(2 * 3600).unwrap(); // UTC+2 (Europe/Berlin)

        // 1. UTC-5 recording spanning >45s (09:10:00 -> 09:14:35)
        let start_ny = ny_tz
            .with_ymd_and_hms(2026, 12, 23, 9, 10, 0)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let body_ny = "[09:10:00] First segment\n[09:14:35] Bookmark anchor segment";
        let end_ny = parse_last_hms_line_ms_in_tz(body_ny, start_ny, &ny_tz).unwrap();
        assert_eq!(end_ny - start_ny, 275_000);

        // 2. UTC+2 midnight rollover (23:58:30 -> 00:02:15 next day)
        let start_berlin = berlin_tz
            .with_ymd_and_hms(2026, 12, 23, 23, 58, 30)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let body_berlin = "[23:58:30] Late call start\n[00:02:15] Past midnight update";
        let end_berlin =
            parse_last_hms_line_ms_in_tz(body_berlin, start_berlin, &berlin_tz).unwrap();
        assert_eq!(end_berlin - start_berlin, 225_000);

        // 3. System-local timezone resolution via `parse_last_hms_line_ms`
        let local_start_dt = chrono::Local::now() - Duration::minutes(5);
        let local_end_dt = local_start_dt + Duration::seconds(130);
        let local_body = format!(
            "[{}] Start\n[{}] End",
            local_start_dt.format("%H:%M:%S"),
            local_end_dt.format("%H:%M:%S")
        );
        let resolved =
            parse_last_hms_line_ms(&local_body, local_start_dt.timestamp_millis()).unwrap();
        let delta_ms = resolved - local_start_dt.timestamp_millis();
        assert!(
            (129_000..=131_000).contains(&delta_ms),
            "system-local [HH:MM:SS] span must resolve accurately (~130s), got delta_ms={delta_ms}"
        );
    }

    #[test]
    fn explicit_recording_started_ms_survives_pending_staging_and_attaches_on_multi_segment_entry() {
        use memoweave_domain::{DeviceId, SourceRef, StreamId};

        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let device = DeviceId::new();

        // A 12-minute mobile recording starts at 10:00:00; segment 2 lands at 10:11:30.
        let t_start = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 10, 0, 0)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let t_seg2 = t_start + 11 * 60_000 + 30_000;
        let t_bm_late = t_start + 10 * 60_000 + 15_000;

        // Bookmark arrives BEFORE transcription with offset_ms=0 but explicit recording_started_ms=t_start!
        let bm_pending = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-long-rec-explicit-start"),
                t_bm_late,
                0,
                Some(t_start),
                Some("decision"),
                Some("十分钟后确认最终报价"),
                Some("依赖 explicit recording_started_ms"),
            )
            .unwrap();
        assert!(bm_pending.timeline_entry_id.is_none());
        assert_eq!(
            bm_pending.source_id.as_deref(),
            Some(format!("mobile-bm-pending:{t_bm_late}:start={t_start}").as_str())
        );

        // Segment 1 creates the timeline entry anchored at t_start; segment 2 appends to the same entry.
        let src1 = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let entry_id = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: entry_id,
            entry_type: "voice".into(),
            source_type: "mobile".into(),
            title: "长会议移动录音".into(),
            body: "[10:00:00] 开场议程讨论\n[10:10:12] 确认最终报价为 88 万元\n[10:11:30] 汇总待办".into(),
            occurred_date: "2026-12-23".into(),
            occurred_time: "10:00".into(),
            occurred_ms: t_start,
            tags: vec!["手机同步".into(), "语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: Some(src1.clone()),
            extra_source_refs: vec![],
            source_label: Some("手机麦克风".into()),
            dedupe_key: None,
            created_ms: t_start,
            updated_ms: t_seg2,
            deleted: false,
        })
        .unwrap();

        // Attachment runs when segment 2 lands at t_seg2 (far from t_start, yet entry.occurred_ms == t_start!).
        let attached = attach_pending_mobile_bookmarks(
            kb,
            entry_id,
            &src1.idempotency_key(),
            t_seg2,
        )
        .unwrap();
        assert_eq!(
            attached, 1,
            "bookmark with explicit recording_started_ms must attach to multi-segment entry"
        );

        let updated = get_bookmark_by_id(kb, &bm_pending.id).unwrap().unwrap();
        assert_eq!(
            updated.timeline_entry_id.as_deref(),
            Some(entry_id.to_string().as_str())
        );

        // Verify correlate_bookmark_to_segment_line resolves the exact closest Chinese transcript line!
        let matched_line = correlate_bookmark_to_segment_line(
            "[10:00:00] 开场议程讨论\n[10:10:12] 确认最终报价为 88 万元\n[10:11:30] 汇总待办",
            t_start,
            t_bm_late,
            0,
        )
        .unwrap();
        assert_eq!(matched_line, "确认最终报价为 88 万元");

        // Regression guard for UTC / non-UTC+8 hosts: Asia/Shanghai [10:00:00] must
        // prefer Asia/Shanghai over UTC rather than drifting +8h inside the 12h window.
        assert!(prefer_shanghai_over_tz(
            "[10:00:00] 开场议程讨论\n[10:10:12] 确认最终报价为 88 万元",
            t_start,
            &chrono::Utc,
        ));
        assert!(!prefer_shanghai_over_tz(
            "[02:00:00] UTC session start\n[02:10:12] UTC decision",
            t_start,
            &chrono::Utc,
        ));
    }
