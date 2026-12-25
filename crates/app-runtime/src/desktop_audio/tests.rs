//! Unit and concurrency tests for proactive audio telemetry, non-blocking restrict, and meeting remote flush.
    use super::*;
    use crate::perception_coalescer::{
        AdaptiveNoiseFloor, SensitivityThresholds, rms_to_dbfs,
    };

    #[test]
    fn adaptive_noise_floor_and_three_sensitivity_presets_behave_deterministically() {
        let quiet = SensitivityThresholds::for_preset("quiet_study");
        let balanced = SensitivityThresholds::for_preset("balanced");
        let noisy = SensitivityThresholds::for_preset("noisy_office");
        assert_eq!(quiet.min_voiced_ms, 650);
        assert_eq!(quiet.min_clip_ms, 1_100);
        assert!((quiet.abs_min_rms - 0.007).abs() < 1e-6);
        assert!((quiet.snr_multiplier - 2.2).abs() < 1e-6);

        assert_eq!(balanced.min_voiced_ms, 900);
        assert_eq!(balanced.min_clip_ms, 1_400);
        assert!((balanced.abs_min_rms - 0.012).abs() < 1e-6);
        assert!((balanced.snr_multiplier - 2.8).abs() < 1e-6);

        assert_eq!(noisy.min_voiced_ms, 1_100);
        assert_eq!(noisy.min_clip_ms, 1_600);
        assert!((noisy.abs_min_rms - 0.020).abs() < 1e-6);
        assert!((noisy.snr_multiplier - 3.5).abs() < 1e-6);

        // Unknown preset falls back cleanly to balanced.
        assert_eq!(SensitivityThresholds::for_preset("unknown"), balanced);

        // dBFS conversion helper bounds
        assert!((rms_to_dbfs(0.0) - (-96.0)).abs() < 1e-3);
        assert!((rms_to_dbfs(1.0) - 0.0).abs() < 1e-3);
        assert!((rms_to_dbfs(0.1) - (-20.0)).abs() < 0.05);

        // Rolling 64-block window & 10th percentile floor estimation
        let mut floor = AdaptiveNoiseFloor::default();
        for i in 0..80 {
            let sample = if i % 8 == 0 { 0.010 } else { 0.018 };
            floor.push_background_rms(sample);
        }
        assert_eq!(floor.sample_count(), 64);
        // 10th percentile of 8 quiet blocks (0.010) + 56 louder blocks (0.018) = 0.010
        assert!((floor.floor_rms() - 0.010).abs() < 1e-4);
        assert!(floor.noise_floor_db() > -41.0 && floor.noise_floor_db() < -39.0);

        // Adaptive threshold rises with floor and caps at 0.08
        assert!((floor.effective_rms_threshold("quiet_study") - 0.022).abs() < 1e-4);
        assert!((floor.effective_rms_threshold("balanced") - 0.028).abs() < 1e-4);
        assert!((floor.effective_rms_threshold("noisy_office") - 0.035).abs() < 1e-4);

        let mut loud_floor = AdaptiveNoiseFloor::default();
        for _ in 0..20 {
            loud_floor.push_background_rms(0.05);
        }
        assert!((loud_floor.effective_rms_threshold("noisy_office") - 0.08).abs() < 1e-5);

        // Clip gating respects both preset duration and adaptive RMS
        assert!(floor.should_reject_clip("balanced", 1_200, 0.05));
        assert!(!floor.should_reject_clip("quiet_study", 1_200, 0.05));
        assert!(floor.should_reject_clip("noisy_office", 2_000, 0.025));
        assert!(!floor.should_reject_clip("noisy_office", 2_000, 0.05));
    }

    #[test]
    fn mic_self_check_verdict_classification_covers_all_conditions() {
        let healthy = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.25,
            0.05,
            0.004,
            0,
            96000,
        );
        assert_eq!(healthy.verdict, "healthy");
        assert!(healthy.signal_detected);
        assert!(!healthy.clipping);

        let quiet = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.012,
            0.004,
            0.001,
            0,
            96000,
        );
        assert_eq!(quiet.verdict, "too_quiet");
        assert!(quiet.signal_detected);

        let muted = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.0002,
            0.0001,
            0.0001,
            0,
            96000,
        );
        assert_eq!(muted.verdict, "muted_or_silent");
        assert!(!muted.signal_detected);

        let clip = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.995,
            0.40,
            0.01,
            32,
            96000,
        );
        assert_eq!(clip.verdict, "clipping");
        assert!(clip.clipping);
    }

    #[test]
    fn audio_restrict_flips_atomic_stop_flags_while_running_locked_and_never_blocks_on_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let audio = root.audio_for_test().clone();

        // Seed an active meeting remote perception grant & synthetic MeetingRemoteStream.
        let meeting_grant_id = GrantId::new();
        let meeting_res = Resource {
            channel: Channel::SystemAudio,
            id: format!("meeting-remote:{}", RunId::new()),
        };
        {
            let snap = root.profile().policy().snapshot().unwrap();
            let mut grants = snap.grants;
            grants.push(Grant {
                id: meeting_grant_id,
                permission: Permission::Perception,
                resources: BTreeSet::from([meeting_res.clone()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            root.profile()
                .policy()
                .replace_grants(snap.epochs.policy, grants, "test-meeting-remote-grant")
                .unwrap();
        }
        let remote_stop = Arc::new(AtomicBool::new(false));
        let remote_cancel = Arc::new(AtomicBool::new(false));
        audio.register_stop_signal(&remote_stop, &remote_cancel, None);

        // Also register an active primary capture/processing stop signal pair.
        let capture_stop = Arc::new(AtomicBool::new(false));
        let cancel_processing = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AudioProgress::default());
        progress
            .proactive_phase
            .store(PROACTIVE_PHASE_RECORDING, Ordering::Release);
        audio.register_stop_signal(&capture_stop, &cancel_processing, Some(&progress));
        assert!(audio.has_active_stop_targets());

        // Hold BOTH the SQLite writer lock AND `audio.running` lock BEFORE installing
        // `meeting_remote` so background `perception_watcher` cannot race and revoke
        // `meeting_grant_id` in SQLite before `restrict()` runs!
        let writer = root.profile().storage().module_writer("STO").unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
        let db_holder = std::thread::spawn(move || {
            writer
                .command(
                    &memoweave_storage::CommandSpec {
                        idempotency_key: "test-hold-sto-during-restrict".into(),
                        input_hash: "a".repeat(64),
                        epochs,
                        compare_and_swap: vec![],
                    },
                    || Ok(()),
                    |_| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        Ok(serde_json::json!(true))
                    },
                )
                .unwrap();
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let _running_guard = audio.running.lock().unwrap();
        {
            let control = CaptureLifecycle::new(meeting_res.id.clone(), audio.boot).unwrap();
            *audio.meeting_remote.lock().unwrap() = Some(MeetingRemoteStream {
                process_id: 9999,
                resource: meeting_res,
                perception: meeting_grant_id,
                version: 1,
                control,
                stop: remote_stop.clone(),
                cancel_processing: remote_cancel.clone(),
                grant_revoked: Arc::new(AtomicBool::new(false)),
                sink: None,
            });
        }

        let started = Instant::now();
        let audio_bg = audio.clone();
        let restrict_handle = std::thread::spawn(move || {
            audio_bg.restrict();
        });
        restrict_handle.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "audio.restrict() must never block on self.running or SQLite writer!"
        );

        assert!(capture_stop.load(Ordering::Acquire));
        assert!(cancel_processing.load(Ordering::Acquire));
        assert!(remote_stop.load(Ordering::Acquire));
        assert!(remote_cancel.load(Ordering::Acquire));
        assert_eq!(
            progress.proactive_phase.load(Ordering::Acquire),
            PROACTIVE_PHASE_OFF
        );

        // Snapshot via WAL ReadView BEFORE releasing `db_holder` so the background
        // `perception_watcher` cannot race and detach the synthetic stream before we assert!
        // `meeting_grant_id` must NOT have been revoked during non-blocking restrict().
        let snap_after_restrict = root.profile().policy().snapshot().unwrap();
        let meeting_grant_after_restrict = snap_after_restrict
            .grants
            .iter()
            .find(|g| g.id == meeting_grant_id)
            .expect("meeting grant must still exist after non-blocking restrict()");
        assert!(
            !meeting_grant_after_restrict.revoked,
            "non-blocking restrict() must not perform synchronous SQLite revocation on meeting_grant_id"
        );

        drop(_running_guard);
        release_tx.send(()).unwrap();
        db_holder.join().unwrap();

        // Deferred cleanup in detach_meeting_remote() still revokes the grant cleanly afterward!
        let epoch_before_detach = snap_after_restrict.epochs.policy;
        audio.detach_meeting_remote(false);
        let snap_after_detach = root.profile().policy().snapshot().unwrap();
        assert!(snap_after_detach.epochs.policy > epoch_before_detach);
        assert!(
            snap_after_detach
                .grants
                .iter()
                .find(|g| g.id == meeting_grant_id)
                .map_or(true, |g| g.revoked),
            "detach_meeting_remote() must revoke or prune meeting_grant_id"
        );
    }

    #[test]
    fn graceful_meeting_remote_detach_preserves_grant_during_tail_flush_and_clears_stop_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let audio = root.audio_for_test().clone();

        let meeting_grant_id = GrantId::new();
        let meeting_res = Resource {
            channel: Channel::SystemAudio,
            id: format!("meeting-remote-flush:{}", RunId::new()),
        };
        let epochs_before = {
            let snap = root.profile().policy().snapshot().unwrap();
            let mut grants = snap.grants;
            grants.push(Grant {
                id: meeting_grant_id,
                permission: Permission::Perception,
                resources: BTreeSet::from([meeting_res.clone()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            root.profile()
                .policy()
                .replace_grants(snap.epochs.policy, grants, "test-meeting-remote-flush-grant")
                .unwrap()
        };

        let remote_stop = Arc::new(AtomicBool::new(false));
        let remote_cancel = Arc::new(AtomicBool::new(false));
        let grant_revoked = Arc::new(AtomicBool::new(false));
        audio.register_stop_signal(&remote_stop, &remote_cancel, None);

        let (flushing_tx, flushing_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();

        let worker_profile = root.profile().clone();
        let worker_stop = remote_stop.clone();
        let worker_cancel = remote_cancel.clone();
        let worker_revoked = grant_revoked.clone();
        let worker = std::thread::spawn(move || {
            // Wait until graceful detach flips `worker_stop`, then enter simulated tail ASR flush.
            while !worker_stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                !worker_cancel.load(Ordering::Acquire),
                "graceful detach_meeting_remote(false) must NOT set cancel_processing"
            );
            flushing_tx.send(()).unwrap();
            finish_rx.recv().unwrap();
            // Worker exit mirrors `spawn_meeting_remote_stream`: mark stop + cancel and revoke grant.
            worker_stop.store(true, Ordering::Release);
            worker_cancel.store(true, Ordering::Release);
            super::meeting::revoke_meeting_perception_grant(
                &worker_profile,
                meeting_grant_id,
                &worker_revoked,
            );
            done_tx.send(()).unwrap();
        });

        {
            let control = CaptureLifecycle::new(meeting_res.id.clone(), audio.boot).unwrap();
            *audio.meeting_remote.lock().unwrap() = Some(MeetingRemoteStream {
                process_id: 9998,
                resource: meeting_res,
                perception: meeting_grant_id,
                version: 1,
                control,
                stop: remote_stop.clone(),
                cancel_processing: remote_cancel.clone(),
                grant_revoked: grant_revoked.clone(),
                sink: Some(worker),
            });
        }

        // Trigger graceful detach while worker flushes its tail.
        let stamp_before = root.profile().policy().cache_stamp().unwrap();
        audio.detach_meeting_remote(false);
        flushing_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker must enter graceful tail flush");

        // 1. During in-flight tail flush, policy epoch & grant MUST stay intact (no premature revocation)
        //    and `has_active_stop_targets()` MUST remain true so Emergency Stop still sees the worker.
        assert!(
            root.profile()
                .policy()
                .cache_is_current(&stamp_before),
            "detach_meeting_remote(false) must NOT bump policy_epoch while remote tail flush is active"
        );
        assert!(
            audio.has_active_stop_targets(),
            "active graceful tail flush worker must remain visible to has_active_stop_targets()"
        );

        // 2. Allow graceful flush to finish and worker to exit cleanly.
        finish_tx.send(()).unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker must finish flush and revoke grant");
        // Drop local test clones so only `stop_signals` holds references, matching real runtime.
        drop(remote_stop);
        drop(remote_cancel);

        // 3. After graceful exit, grant is revoked AND `has_active_stop_targets()` cleanly returns false.
        let snap_after = root.profile().policy().snapshot().unwrap();
        assert!(snap_after.epochs.policy > epochs_before.policy);
        assert!(
            snap_after
                .grants
                .iter()
                .find(|g| g.id == meeting_grant_id)
                .map_or(true, |g| g.revoked),
            "remote worker exit must revoke meeting_grant_id once tail flush completes"
        );
        assert!(
            !audio.has_active_stop_targets(),
            "has_active_stop_targets() must return false after graceful worker exit"
        );
    }

    #[test]
    fn phase2_long_meeting_salient_cap_bookmark_weaving_and_late_remote_tail_closure() {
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

        let rec = Arc::new(crate::system_ergonomics::MeetingSessionRecorder::default());
        let start_ms = chrono::Utc::now().timestamp_millis() - 3_600_000;
        let end_ms = chrono::Utc::now().timestamp_millis() - 2_000;
        rec.on_meeting_active("腾讯会议", start_ms);

        // Simulate a 700-segment long meeting (> 600 cap): opening lines + filler middle + late salient decisions!
        for i in 0..700usize {
            let ts = start_ms + (i as i64) * 5_000;
            if i == 0 {
                rec.record_segment_at("主持人", "开场同步今天季度发布评审议程。", ts);
            } else if i == 695 {
                rec.record_segment_at("林知微", "最终决定：下周三前完成核心链路灰度发布并验收。", ts);
            } else if i == 698 {
                rec.record_segment_at("王强", "待办：王强负责周二前提交压测监控指标核对单。", ts);
            } else {
                rec.record_segment_at("参会人", &format!("常规背景讨论第 {i} 段内容"), ts);
            }
        }

        // Seed 2 in-span bookmarks + 1 out-of-span bookmark in `kbg_audio_bookmarks`.
        let kb = root.kb_store_for_test();
        kb.commit_kbg("seed_phase2_meeting_bookmarks", "test", |tx| {
            tx.execute(
                "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
                 VALUES('bm-act',NULL,NULL,120000,'确认容灾演练窗口','action','周五18点前',?1),
                       ('bm-dec',NULL,NULL,240000,'采用双活架构方案','decision','',?2),
                       ('bm-out',NULL,NULL,0,'无关会外书签','decision','',?3)",
                memoweave_storage::rusqlite::params![start_ms + 120_000, start_ms + 240_000, end_ms + 180_000],
            )?;
            Ok(serde_json::json!(true))
        })
        .unwrap();

        let finished = rec
            .on_meeting_ended(end_ms)
            .expect("finished meeting session");
        assert_eq!(finished.segment_count, 700);
        assert_eq!(finished.detailed_utterances.len(), 600);
        assert!(
            finished.utterances.iter().any(|u| u.contains("开场同步")),
            "opening lines must be preserved under salient cap"
        );
        assert!(
            finished.utterances.iter().any(|u| u.contains("下周三前完成核心链路灰度发布")),
            "late decision past segment 600 must NOT be dropped"
        );

        // Simulate a pre-insert late utterance arriving right after `on_meeting_ended()` before insert.
        rec.record_segment_at(
            "周敏",
            "补充结论：周敏负责同步安全审计计划。",
            end_ms + 500,
        );

        let card = root
            .record_finished_meeting_summary_if_enabled(finished)
            .expect("post-meeting summary card must persist");
        assert_eq!(card.segment_count, 701);
        assert!(card.speakers.iter().any(|s| s == "周敏"));
        assert!(
            card.action_items
                .iter()
                .any(|a| a.contains("【书签待办】确认容灾演练窗口（周五18点前）")),
            "in-span action bookmark must be woven into action_items: {:?}",
            card.action_items
        );
        assert!(
            card.key_points
                .iter()
                .any(|k| k.contains("【书签决策】采用双活架构方案")),
            "in-span decision bookmark must be woven into key_points: {:?}",
            card.key_points
        );
        assert!(
            !card.key_points.iter().any(|k| k.contains("无关会外书签")),
            "out-of-span bookmark must NOT pollute meeting summary"
        );

        // Simulate TWO concurrent late graceful-tail utterances (mic + remote loopback) arriving
        // simultaneously after summary persistence: atomic SQLite read-modify-write must preserve BOTH!
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let r1 = rec.clone();
        let b1 = barrier.clone();
        let t1 = std::thread::spawn(move || {
            b1.wait();
            r1.record_segment_at(
                "远端 · 腾讯会议",
                "补充确认：陈明负责周一前提交回滚预案核对表。",
                end_ms + 3_000,
            );
        });
        let r2 = rec.clone();
        let b2 = barrier.clone();
        let t2 = std::thread::spawn(move || {
            b2.wait();
            r2.record_segment_at(
                "我方尾段",
                "补充决定：由李娜负责周四前核对生产监控告警阈值。",
                end_ms + 3_100,
            );
        });
        t1.join().unwrap();
        t2.join().unwrap();

        let updated = kb
            .get_post_meeting_summary(&card.id)
            .unwrap()
            .expect("persisted meeting summary");
        assert_eq!(
            updated.segment_count, 703,
            "both concurrent late-tail updates must increment segment_count without lost update"
        );
        assert!(updated.speakers.iter().any(|s| s == "远端 · 腾讯会议"));
        assert!(updated.speakers.iter().any(|s| s == "我方尾段"));
        assert!(
            updated
                .action_items
                .iter()
                .any(|a| a.contains("陈明负责周一前提交回滚预案核对表")),
            "remote late-tail action item must survive concurrent update: {:?}",
            updated.action_items
        );
        assert!(
            updated
                .action_items
                .iter()
                .any(|a| a.contains("李娜负责周四前核对生产监控告警阈值")),
            "local late-tail action item must survive concurrent update: {:?}",
            updated.action_items
        );
    }

    #[test]
    fn phase3_sleep_wake_clock_drift_reconnect_backoff_and_wake_session_flush() {
        // 1. Deterministic sleep/hibernate wake detection covering BOTH Windows QPC-advancing
        //    S3/Modern Standby/S4 suspend gaps AND QPC-paused hibernate / NTP wall-clock jumps.
        assert!(!ClockDriftDetector::is_wake_gap(1_000, 1_000, WAKE_CLOCK_JUMP_MS));
        assert!(!ClockDriftDetector::is_wake_gap(1_500, 1_520, WAKE_CLOCK_JUMP_MS));
        assert!(!ClockDriftDetector::is_wake_gap(5_000, 20_000, WAKE_CLOCK_JUMP_MS));
        assert!(!ClockDriftDetector::is_wake_gap(15_000, 15_000, WAKE_CLOCK_JUMP_MS));
        assert!(
            ClockDriftDetector::is_wake_gap(1_500, 35_000, WAKE_CLOCK_JUMP_MS),
            "wall-clock forward jump >= 30s (QPC-paused sleep/NTP) must trigger"
        );
        assert!(
            ClockDriftDetector::is_wake_gap(1_500, 8 * 3_600_000, WAKE_CLOCK_JUMP_MS),
            "8-hour QPC-paused hibernate wake must trigger"
        );
        assert!(
            ClockDriftDetector::is_wake_gap(8 * 3_600_000, 8 * 3_600_000, WAKE_CLOCK_JUMP_MS),
            "8-hour Windows 10/11 QPC-advancing Modern Standby / S3 / S4 wake must trigger"
        );
        assert!(
            ClockDriftDetector::is_wake_gap(45_000, 45_000, WAKE_CLOCK_JUMP_MS),
            "45s QPC-advancing suspend gap on 1.5s audio watcher tick must trigger"
        );
        assert!(
            !ClockDriftDetector::is_wake_gap(45_000, 45_000, 60_000),
            "45s interval under 60s screen-worker threshold must NOT false-trigger"
        );
        assert!(
            ClockDriftDetector::is_wake_gap(65_000, 65_000, 60_000),
            "65s QPC-advancing suspend gap on screen worker must trigger"
        );
        assert!(
            ClockDriftDetector::is_wake_gap(1_500, -40_000, WAKE_CLOCK_JUMP_MS),
            "backward NTP clock step >= 30s must trigger"
        );

        // 2. Bounded exponential reconnect backoff (`2s -> 4s -> 8s -> 15s -> 30s` cap).
        let mut backoff = ReconnectBackoff::default();
        let t0 = Instant::now();
        assert!(backoff.can_attempt(t0));
        let expected_secs = [2u64, 4, 8, 15, 30, 30, 30];
        let mut cursor = t0;
        for (idx, &secs) in expected_secs.iter().enumerate() {
            let delay = backoff.record_failure(cursor);
            assert_eq!(delay, Duration::from_secs(secs), "step {idx} mismatch");
            assert!(!backoff.can_attempt(cursor + Duration::from_secs(secs) - Duration::from_millis(1)));
            assert!(backoff.can_attempt(cursor + Duration::from_secs(secs)));
            cursor += Duration::from_secs(secs);
        }
        assert_eq!(backoff.consecutive_failures(), 7);
        backoff.record_success();
        assert_eq!(backoff.consecutive_failures(), 0);
        assert!(backoff.can_attempt(t0));

        // 3. `handle_wake_jump()` flushes active coalescer audio & screen sessions AND resets backoff.
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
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
        let audio = root.audio_for_test();
        let t_base = crate::kb_store::now_ms();
        let pre_sleep_id = coalescer
            .record_audio_segment("桌面麦克风", "休眠前确认了第一阶段计划。", None, t_base)
            .expect("pre-sleep audio entry");
        assert_eq!(coalescer.active_audio_entry_id(), Some(pre_sleep_id));

        {
            let mut b = audio.proactive_backoff.lock().unwrap();
            b.record_failure(Instant::now());
            b.record_failure(Instant::now());
            assert_eq!(b.consecutive_failures(), 2);
        }

        // Trigger wake recovery handler.
        audio.handle_wake_jump();
        assert_eq!(
            coalescer.active_audio_entry_id(),
            None,
            "wake jump must flush pre-sleep coalescer audio session"
        );
        assert_eq!(
            audio.proactive_backoff.lock().unwrap().consecutive_failures(),
            0,
            "wake jump must reset reconnect backoff for immediate post-wake recovery"
        );

        // Next utterance after wake starts a clean NEW timeline entry rather than merging into pre-sleep!
        let post_wake_id = coalescer
            .record_audio_segment("桌面麦克风", "次日唤醒后开始新的需求评审。", None, t_base + 5_000)
            .expect("post-wake audio entry");
        assert_ne!(
            post_wake_id, pre_sleep_id,
            "post-wake utterance must NOT merge into flushed pre-sleep session"
        );
    }
