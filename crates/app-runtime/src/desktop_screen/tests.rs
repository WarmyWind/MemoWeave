//! Unit tests for desktop screen capture status, grant pruning, non-blocking restrict, and episode transitions.
    use super::*;

    fn sample(state: &str, input_stopped: bool, cleanup_pending: bool) -> ScreenCaptureState {
        ScreenCaptureState {
            label: "ocr-live-test-8842.txt - Notepad".into(),
            state: state.into(),
            frames: 0,
            stored_frames: 0,
            parsed_frames: 0,
            processing_failures: 0,
            input_stopped,
            cleanup_pending,
            last_source: None,
        }
    }

    #[test]
    fn screen_source_status_maps_armed_waiting_active_paused_stopped_and_failed() {
        assert_eq!(screen_source_status(None).state, Readiness::NotReady);
        let waiting = screen_source_status(Some(&sample("waiting_window", false, false)));
        assert_eq!(waiting.state, Readiness::WaitingAck);
        assert_eq!(waiting.detail, "等待获准窗口回到前台且完整可见");

        let observing = screen_source_status(Some(&sample("observing", false, false)));
        assert_eq!(observing.state, Readiness::Ready);

        let pausing = screen_source_status(Some(&sample("pausing", false, true)));
        assert_eq!(pausing.state, Readiness::WaitingAck);

        let paused = screen_source_status(Some(&sample("paused", true, false)));
        assert_eq!(paused.state, Readiness::Paused);

        let stopped = screen_source_status(Some(&sample("stopped", true, false)));
        assert_eq!(stopped.state, Readiness::NotReady);
        assert_eq!(stopped.detail, "工作窗口感知已停止");

        let unavailable = screen_source_status(Some(&sample("unavailable", true, false)));
        assert_eq!(unavailable.state, Readiness::Failed);

        let blocked = screen_source_status(Some(&sample("storage_blocked", true, false)));
        assert_eq!(blocked.state, Readiness::Failed);
    }

    #[test]
    fn repeated_screen_window_switches_keep_grants_bounded_and_memory_valid_past_180_days() {
        let now = chrono::Utc::now();
        let mut grants = Vec::new();
        let mut prev_perception: Option<GrantId> = None;
        let mut stored_resources = Vec::new();
        let mut empty_resources = Vec::new();
        let mut pending_unused = Vec::new();

        for i in 0..50usize {
            let res = Resource {
                channel: Channel::Window,
                id: format!("root-screen:session-{i}"),
            };
            let perc = GrantId::new();
            prepare_screen_start_grants(
                &mut grants,
                &pending_unused,
                prev_perception,
                res.clone(),
                perc,
                now,
            );
            pending_unused.clear();
            // Simulate stop before next window switch.
            assert!(memoweave_policy::revoke_grant(&mut grants, perc, now));
            prev_perception = Some(perc);
            if i % 5 == 0 {
                // Window stored frames: keep its memory authorization!
                stored_resources.push(res);
            } else {
                // Window stored 0 frames: mark for cleanup on next switch.
                empty_resources.push(res.clone());
                pending_unused.push(res);
            }
        }
        // Final switch flushes remaining pending_unused.
        let final_res = Resource {
            channel: Channel::Window,
            id: "root-screen:session-final".into(),
        };
        let final_perc = GrantId::new();
        prepare_screen_start_grants(
            &mut grants,
            &pending_unused,
            prev_perception,
            final_res.clone(),
            final_perc,
            now,
        );

        // Total Grant entries stay strictly bounded: 1 active Perception + <= MAX_RETAINED_REVOKED_GRANTS revoked + 1 consolidated Memory.
        assert!(
            grants.len() <= memoweave_policy::MAX_RETAINED_REVOKED_GRANTS + 2,
            "grants grew unboundedly after 50 window switches: len={}",
            grants.len()
        );
        let mem_grants: Vec<&Grant> = grants
            .iter()
            .filter(|g| g.permission == Permission::Memory && !g.revoked)
            .collect();
        assert_eq!(mem_grants.len(), 1);
        assert_eq!(mem_grants[0].expires_at, None);
        for res in &empty_resources {
            assert!(!mem_grants[0].resources.contains(res));
        }

        // Stored screen window resources remain valid past 180 days (365d & 3650d), while empty ones were pruned.
        let snap = PolicySnapshot {
            epochs: Epochs {
                policy: 51,
                deletion: 1,
            },
            grants,
        };
        for res in &stored_resources {
            let q = ScopeQuery {
                stage: Stage::QueryDisplay,
                resource: res.clone(),
                purpose: "work_memory".into(),
                use_scope: UseScope::LongTerm,
                route: DataRoute::LocalProcess,
                epochs: snap.epochs.clone(),
            };
            assert!(snap.decide(&q, now + chrono::Duration::days(365)).allowed);
            assert!(snap.decide(&q, now + chrono::Duration::days(3650)).allowed);
        }
    }

    #[test]
    fn screen_restrict_flips_atomic_stop_signal_even_while_running_mutex_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let screen = root.screen_for_test().clone();
        screen.arm_waiting_window_for_test("busy-lock-window");

        // Hold `self.running` lock so `try_lock()` inside `restrict()` fails.
        let guard = screen.running.lock().unwrap();
        let r = guard.as_ref().unwrap();
        r.paused.store(true, Ordering::Release);
        let stop_ref = r.stop.clone();
        let paused_ref = r.paused.clone();

        let screen_bg = screen.clone();
        let started = Instant::now();
        let t = std::thread::spawn(move || {
            screen_bg.restrict();
        });
        t.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "restrict() must never block on self.running"
        );
        assert!(
            stop_ref.load(Ordering::Acquire),
            "restrict() must set stop=true via atomic stop_signals even when self.running is busy"
        );
        assert!(
            !paused_ref.load(Ordering::Acquire),
            "restrict() must clear paused=false via atomic stop_signals"
        );
        drop(guard);
    }

    #[test]
    fn screen_episode_transition_preserves_new_window_episode_while_flushing_coalescer() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let screen = root.screen_for_test().clone();

        let t0 = 1_760_000_000_000u64;
        let t1 = t0 + 5_000;
        let t2 = t1 + 20_000;
        {
            let mut tracker = screen.episode_tracker.lock().unwrap();
            let _ = tracker.on_window_focus("Code.exe", "app.rs - MemoWeave", t0);
            tracker.note_frame(
                memoweave_capture_screen_windows::perceptual::FrameTransition::MajorVisualShift(
                    memoweave_capture_screen_windows::perceptual::FrameDiff {
                        resolution_changed: false,
                        full_dhash_dist: 32,
                        body_dhash_dist: 32,
                        changed_tiles: 24,
                        body_changed_tiles: 16,
                        max_body_delta: 80,
                    },
                ),
                t0 + 1_000,
            );
            // Initial switch enters brief-glance hold; staying >15s commits genuine transition.
            let hold = tracker.on_window_focus("WINWORD.EXE", "Q4汇报方案.docx", t1);
            assert!(matches!(
                hold,
                memoweave_capture_screen_windows::episode::EpisodeDecision::HoldDuringGlance { .. }
            ));
            let decision = tracker.on_window_focus("WINWORD.EXE", "Q4汇报方案.docx", t2);
            assert!(
                matches!(
                    decision,
                    memoweave_capture_screen_windows::episode::EpisodeDecision::Transition {
                        closed: Some(_),
                        ..
                    }
                ),
                "sustained switch after 20s must close Window A and open Window B"
            );
        }

        // Transition stop flushes coalescer (flush_prev=true) without clearing the newly opened episode.
        let _ = screen.stop_auto_inner(true, false);
        {
            let tracker = screen.episode_tracker.lock().unwrap();
            let active = tracker
                .active_episode()
                .expect("Window B episode must stay active immediately after transition stop");
            assert_eq!(active.context.process_norm, "winword");
            assert!(active.context.topic_stem.contains("Q4汇报方案"));
            assert!(tracker.has_warm_episode(t2 + 5_000));
        }

        // Explicit full stop (flush_tracker=true) cleanly closes the tracker episode.
        let _ = screen.stop_auto_inner(true, true);
        assert!(
            screen
                .episode_tracker
                .lock()
                .unwrap()
                .active_episode()
                .is_none()
        );
    }

    #[test]
    fn phase2_episode_aware_screen_coalescing_merges_dirty_and_workspace_switches_and_batches_bg_writes() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {},
            })
            .unwrap()
        else {
            panic!();
        };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        })
        .unwrap();

        let coalescer = root.perception_coalescer_for_test();
        let kb = root.kb_store_for_test();
        let storage = root.profile().storage();
        let bg_before = storage.write_telemetry().background_commits;
        let interactive_before = storage.write_telemetry().interactive_commits;

        let t0 = chrono::Utc::now().timestamp_millis() - 120_000;
        let ctx1 = memoweave_capture_screen_windows::episode::normalize_work_context(
            "Code.exe",
            "app.rs - MemoWeave - Visual Studio Code",
        );
        let id1 = coalescer
            .record_screen_frame_with_context(
                &ctx1.canonical_key,
                "Visual Studio Code",
                "app.rs - MemoWeave - Visual Studio Code",
                "林知微确认网关预算 150 万\n织记项目架构评审",
                None,
                None,
                t0,
                false,
                Some(&ctx1),
            )
            .expect("first IDE frame must record");

        // Switching to a dirty file inside the SAME IDE workspace must coalesce into the SAME episode!
        let ctx2 = memoweave_capture_screen_windows::episode::normalize_work_context(
            "Code.exe",
            "*lib.rs - MemoWeave - Visual Studio Code",
        );
        assert_eq!(ctx1.canonical_key, ctx2.canonical_key);
        let id2 = coalescer
            .record_screen_frame_with_context(
                &ctx2.canonical_key,
                "Visual Studio Code",
                "*lib.rs - MemoWeave - Visual Studio Code",
                "林知微确认网关预算 150 万\n陈明补充性能基线数据",
                None,
                None,
                t0 + 30_000,
                false,
                Some(&ctx2),
            )
            .expect("second IDE frame must coalesce");
        assert_eq!(id1, id2, "same IDE workspace with dirty marker must coalesce into 1 episode");

        // Switching to Feishu chat starts a distinct work episode with clean normalized topic & 沟通 tag.
        let ctx3 = memoweave_capture_screen_windows::episode::normalize_work_context(
            "Feishu.exe",
            "(3) 产品评审群 - 飞书",
        );
        let id3 = coalescer
            .record_screen_frame_with_context(
                &ctx3.canonical_key,
                "飞书",
                "(3) 产品评审群 - 飞书",
                "明天上午十点同步上线清单",
                None,
                None,
                t0 + 60_000,
                false,
                Some(&ctx3),
            )
            .expect("chat episode must start cleanly");
        assert_ne!(id1, id3);

        let ide_entry = kb.get_timeline_entry(id1).unwrap().unwrap();
        assert!(
            ide_entry.title.contains("MemoWeave") && !ide_entry.title.contains('*'),
            "screen timeline title should use clean normalized topic: {}",
            ide_entry.title
        );
        assert!(ide_entry.tags.iter().any(|t| t == "开发"));
        assert!(ide_entry.body.contains("陈明补充性能基线数据"));
        let chat_entry = kb.get_timeline_entry(id3).unwrap().unwrap();
        assert!(chat_entry.tags.iter().any(|t| t == "沟通"));
        assert!(
            !chat_entry.title.contains("(3)"),
            "unread badge should be stripped from screen episode title: {}",
            chat_entry.title
        );

        // Passive perception commits MUST run at WritePriority::Background (zero interactive blocking).
        let telem = storage.write_telemetry();
        assert!(
            telem.background_commits >= bg_before + 3,
            "expected batched background commits for screen episodes + entity links: before={bg_before} after={}",
            telem.background_commits
        );
        assert_eq!(
            telem.interactive_commits, interactive_before,
            "passive screen coalescing must not issue interactive-priority SQLite writes"
        );

        // Verify TTL hotword cache hits AND invalidates immediately when a new KB project is added.
        let _ = coalescer.kb_hotword_terms();
        let now_ts = crate::kb_store::now_ms();
        kb.upsert_node(&crate::kb_store::StoredKbNode {
            id: "proj-hotword-cache-test".into(),
            kind: "project".into(),
            title: "天枢智能中台".into(),
            summary: String::new(),
            tags: Vec::new(),
            aliases: Vec::new(),
            project_id: Some("proj-hotword-cache-test".into()),
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: Vec::new(),
            created_ms: now_ts,
            updated_ms: now_ts,
            deleted: false,
        })
        .unwrap();
        let terms_after = coalescer.kb_hotword_terms();
        assert!(
            terms_after.iter().any(|t| t == "天枢智能中台"),
            "hotword TTL cache must invalidate immediately on KB mutation: {terms_after:?}"
        );
        assert!(
            coalescer
                .active_project_names()
                .iter()
                .any(|p| p == "天枢智能中台")
        );

        // Verify indexed auto-archive (`list_timeline_entries_before`) archives old entries & spares recent ones.
        let old_ts = now_ts - 45 * 86_400_000;
        let old_id = EntityId::new();
        kb.upsert_timeline_entry(&crate::kb_store::StoredTimelineEntry {
            id: old_id,
            entry_type: "work_event".into(),
            source_type: "screen".into(),
            title: "45天前旧记录".into(),
            body: "旧工作内容".into(),
            occurred_date: "2026-01-01".into(),
            occurred_time: "09:00".into(),
            occurred_ms: old_ts,
            tags: vec!["窗口".into()],
            project_id: None,
            person_ids: Vec::new(),
            todo_status: None,
            source_ref: None,
            extra_source_refs: Vec::new(),
            source_label: None,
            dedupe_key: None,
            created_ms: old_ts,
            updated_ms: old_ts,
            deleted: false,
        })
        .unwrap();
        let arch = crate::perception_coalescer::run_auto_archive_at(kb, 30, now_ts).unwrap();
        assert_eq!(arch.archived_count, 1, "only the 45-day-old entry must be archived");
    }

    #[test]
    fn phase3_streaming_sha256_clock_anchor_rotation_empty_hotword_cache_and_condvar_shutdown() {
        // 1. Streaming 64 KiB SHA-256 verification (multi-chunk > 200 KiB, zero Vec<u8> alloc).
        let tmp = tempfile::tempdir().unwrap();
        let bin_path = tmp.path().join("fake-worker.exe");
        let mut payload = vec![0x5Au8; 200_000];
        payload[0] = b'M';
        payload[1] = b'Z';
        payload[199_999] = 0xA5;
        std::fs::write(&bin_path, &payload).unwrap();
        let expected_sha = format!("{:x}", Sha256::digest(&payload));

        assert!(verify_file_sha256_streaming(&bin_path, &expected_sha));
        assert!(!verify_file_sha256_streaming(&bin_path, &"0".repeat(64)));
        // Mutate 1 byte at tail -> streaming hash must reject immediately!
        payload[199_999] ^= 0x01;
        std::fs::write(&bin_path, &payload).unwrap();
        assert!(!verify_file_sha256_streaming(&bin_path, &expected_sha));
        assert!(!verify_file_sha256_streaming(
            &tmp.path().join("missing.exe"),
            &expected_sha
        ));

        // 2. ClockAnchor 12h rotation & wake-jump policy.
        assert!(!should_refresh_screen_clock(false, Duration::from_secs(3600)));
        assert!(!should_refresh_screen_clock(false, Duration::from_secs(11 * 3600 + 3599)));
        assert!(should_refresh_screen_clock(false, Duration::from_secs(12 * 3600)));
        assert!(should_refresh_screen_clock(true, Duration::from_secs(5)));

        // 3. Empty-KB hotword cache hits cleanly on lock-free `storage_memory_seq()`, and
        //    invalidates immediately when a project is added. Also verifies Condvar shutdown speed!
        let profile_dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(profile_dir.path(), None).unwrap();
        let snap = root.profile().policy().snapshot().unwrap();
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: snap.epochs.policy,
            },
        })
        .unwrap();

        let coalescer = root.perception_coalescer_for_test();
        let kb = root.kb_store_for_test();
        let seq_empty = kb.storage_memory_seq();
        let empty_terms = coalescer.kb_hotword_terms();
        assert!(empty_terms.is_empty());
        assert_eq!(
            coalescer.hotword_cache_snapshot(),
            Some((seq_empty, 0)),
            "empty KB must populate hotword cache keyed by storage_memory_seq()"
        );

        let now_ts = crate::kb_store::now_ms();
        kb.upsert_node(&crate::kb_store::StoredKbNode {
            id: "proj-phase3-hotword".into(),
            kind: "project".into(),
            title: "零拷贝高可靠引擎".into(),
            summary: String::new(),
            tags: Vec::new(),
            aliases: Vec::new(),
            project_id: Some("proj-phase3-hotword".into()),
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: Vec::new(),
            created_ms: now_ts,
            updated_ms: now_ts,
            deleted: false,
        })
        .unwrap();
        let seq_after = kb.storage_memory_seq();
        assert!(seq_after > seq_empty);
        let refreshed = coalescer.kb_hotword_terms();
        assert!(refreshed.iter().any(|t| t == "零拷贝高可靠引擎"));
        assert_eq!(coalescer.hotword_cache_snapshot(), Some((seq_after, 1)));

        // Drop DesktopRoot -> Condvar-driven `ordinary-frame-expiry` thread exits immediately.
        let drop_start = Instant::now();
        drop(root);
        assert!(
            drop_start.elapsed() < Duration::from_secs(3),
            "Condvar-driven screen cleanup thread must shut down promptly without 15s wait"
        );
    }
