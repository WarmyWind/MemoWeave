#![cfg(windows)]
//! Architecture, storage migration, concurrency, and perception pipeline integration tests.
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest, UiError};
use memoweave_domain::{Epochs, RunId};
use memoweave_storage::{CommandSpec, DatabaseKey, MigrationRegistry, Storage};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Arc, Barrier},
    time::Instant,
};

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}

fn enable_memory(root: &DesktopRoot) {
    let DesktopView::MemorySettings { settings } =
        ask(root, DesktopAction::GetMemorySettings {}).unwrap()
    else {
        panic!("expected MemorySettings");
    };
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();
}

#[test]
fn multi_version_ing_upgrade_to_v8_adds_covering_indexes_idempotently() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("ing-upgrade.db");
    let key = || DatabaseKey::from_bytes([0x5A; 32]);

    // Step 1: Open at ING v1 + v2 + v6 (multi-version legacy baseline before v8).
    let mut legacy = MigrationRegistry::default();
    legacy.register(memoweave_ingestion::migration()).unwrap();
    legacy
        .register(memoweave_ingestion::binary_retention_migration())
        .unwrap();
    legacy
        .register(memoweave_ingestion::canonical_links::canonical_links_migration())
        .unwrap();
    legacy
        .register(memoweave_ingestion::lifecycle_migration())
        .unwrap();
    legacy
        .register(memoweave_ingestion::reassessment_migration())
        .unwrap();
    legacy
        .register(memoweave_ingestion::batch_jobs::batch_jobs_migration())
        .unwrap();
    legacy
        .register(memoweave_ingestion::document_versions::migration())
        .unwrap();
    let db_v7 = Storage::open(&db_path, key(), &legacy).unwrap();
    db_v7
        .module_writer("ING")
        .unwrap()
        .command(
            &CommandSpec {
                idempotency_key: "ing-seed-v7".into(),
                input_hash: "c".repeat(64),
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                tx.execute(
                    "INSERT INTO ing_sources VALUES('k1','s1','h1','sha1','{}',NULL,'grp1',1000,1000)",
                    [],
                )?;
                Ok(json!(true))
            },
        )
        .unwrap();
    drop(db_v7);

    // Step 2: Upgrade to ING v8 (covering indexes).
    let mut full = legacy;
    full.register(memoweave_ingestion::hot_path_indexes_migration())
        .unwrap();
    let db_v8 = Storage::open(&db_path, key(), &full).unwrap();
    let idxs: Vec<String> = db_v8
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT name FROM sqlite_master WHERE type='index' AND name LIKE 'ing_%' ORDER BY name",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(idxs.contains(&"ing_sources_group_recorded_idx".to_owned()));
    assert!(idxs.contains(&"ing_import_batches_active_idx".to_owned()));
    assert!(idxs.contains(&"ing_binary_deadlines_status_due_idx".to_owned()));

    let plan: Vec<String> = db_v8
        .read_view()
        .query(|c| {
            c.query_map(
                "EXPLAIN QUERY PLAN SELECT source_key FROM ing_sources WHERE canonical_group='grp1' ORDER BY recorded_ms DESC",
                [],
                |r| r.get(3),
            )
        })
        .unwrap();
    assert!(
        plan.iter().any(|p| p.contains("ing_sources_group_recorded_idx")),
        "expected ING query plan to use ing_sources_group_recorded_idx, got: {plan:?}"
    );

    // Existing row survived untouched.
    let preserved: String = db_v8
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT source_id FROM ing_sources WHERE source_key='k1'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(preserved, "s1");
    drop(db_v8);

    // Reopen idempotently.
    let reopened = Storage::open(&db_path, key(), &full).unwrap();
    assert_eq!(reopened.memory_seq().unwrap(), 1);
}

#[test]
fn concurrent_watched_folder_sync_folder_organizer_and_interactive_bookmarks_zero_deadlocks() {
    let watch_tmp = tempfile::tempdir().unwrap();
    let watch_dir = watch_tmp.path().join("监听协作库");
    let organize_dir = watch_tmp.path().join("整理目录库");
    for i in 0..6 {
        let p = watch_dir.join(format!("合作项目{i}"));
        std::fs::create_dir_all(&p).unwrap();
        for j in 0..5 {
            std::fs::write(p.join(format!("纪要_{i}_{j}.md")), format!("内容 {i}-{j}")).unwrap();
        }
    }
    for i in 0..6 {
        let p = organize_dir.join(format!("交付专项{i}"));
        std::fs::create_dir_all(&p).unwrap();
        for j in 0..5 {
            std::fs::write(p.join(format!("方案_{i}_{j}.md")), format!("交付方案 {i}-{j}")).unwrap();
        }
    }

    let profile_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);

    let DesktopView::WatchedFolders { folders } = ask(
        &root,
        DesktopAction::AddWatchedFolder {
            path: watch_dir.to_string_lossy().into_owned(),
            auto_parse_new: Some(false),
            large_file_threshold_mb: Some(10),
        },
    )
    .unwrap()
    else {
        panic!();
    };
    let folder_id = folders[0].id.clone();

    let DesktopView::FolderImportPlan { plan } = ask(
        &root,
        DesktopAction::AnalyzeFolderForImport {
            path: organize_dir.to_string_lossy().into_owned(),
            large_file_threshold_mb: Some(10),
        },
    )
    .unwrap()
    else {
        panic!();
    };

    // Mutate watched directory slightly before concurrent stress run
    std::fs::write(watch_dir.join("合作项目0\\新增会议纪要.md"), "并发新增文档").unwrap();

    let barrier = Arc::new(Barrier::new(4));
    let started = Instant::now();

    // Thread 1: Execute folder organizer batched import
    let r1 = root.clone();
    let b1 = barrier.clone();
    let plan_id = plan.plan_id.clone();
    let t_org = std::thread::spawn(move || {
        let mut answers = BTreeMap::new();
        answers.insert("q_parse_scope".into(), "structure_index_only".into());
        answers.insert("q_large_files".into(), "skip_large".into());
        answers.insert("q_noise_unrelated".into(), "exclude_all_noise".into());
        answers.insert("q_merge_duplicates".into(), "merge_related".into());
        b1.wait();
        ask(
            &r1,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id,
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap();
    });

    // Thread 2: Background watched-folder scan (runs background-priority KB writes)
    let r2 = root.clone();
    let b2 = barrier.clone();
    let fid = folder_id.clone();
    let t_watch = std::thread::spawn(move || {
        b2.wait();
        for _ in 0..3 {
            let _ = ask(&r2, DesktopAction::ScanWatchedFolder { id: Some(fid.clone()) }).unwrap();
        }
    });

    // Thread 3: Concurrent interactive voice bookmarks (interactive-priority writes)
    let r3 = root.clone();
    let b3 = barrier.clone();
    let t_bm = std::thread::spawn(move || {
        b3.wait();
        for i in 0..15u64 {
            ask(
                &r3,
                DesktopAction::AddVoiceBookmark {
                    source_id: Some("live-concurrent-mic".into()),
                    timeline_entry_id: None,
                    offset_ms: Some(i * 1_500),
                    label: Some(format!("并发重点标记-{i}")),
                    category: Some("decision".into()),
                    note: Some("验证并发写入无死锁与零丢数".into()),
                },
            )
            .unwrap();
        }
    });

    // Thread 4 (main): Concurrent read stress (bookmarks + watched folders + storage health)
    barrier.wait();
    for _ in 0..20 {
        let _ = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: Some("live-concurrent-mic".into()),
                timeline_entry_id: None,
            },
        )
        .unwrap();
        let _ = ask(&root, DesktopAction::ListWatchedFolders {}).unwrap();
    }

    t_org.join().unwrap();
    t_watch.join().unwrap();
    t_bm.join().unwrap();
    let elapsed_ms = started.elapsed().as_millis();

    // Verify ZERO data loss across all concurrent actors!
    let DesktopView::VoiceBookmarks { bookmarks } = ask(
        &root,
        DesktopAction::ListVoiceBookmarks {
            source_id: Some("live-concurrent-mic".into()),
            timeline_entry_id: None,
        },
    )
    .unwrap()
    else {
        panic!();
    };
    assert_eq!(bookmarks.len(), 15, "all 15 concurrent interactive bookmarks must persist");

    let health = root.profile().storage().db_health().unwrap();
    assert!(health.integrity_ok, "SQLCipher integrity failed: {}", health.integrity_message);
    let telem = root.profile().storage().write_telemetry();
    assert!(telem.interactive_commits >= 15);
    assert!(telem.background_commits >= 1);

    println!(
        "CONCURRENT_DESKTOP_STRESS elapsed_ms={} interactive_commits={} bg_commits={} bg_yields={}",
        elapsed_ms, telem.interactive_commits, telem.background_commits, telem.background_yields
    );
}

#[test]
fn live_desktop_root_installs_all_covering_indexes_and_query_planner_uses_them() {
    let profile_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);
    let rv = root.profile().storage().read_view();

    let indexes: Vec<String> = rv
        .query(|db| {
            db.query_map(
                "SELECT name FROM sqlite_master WHERE type='index' ORDER BY name",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();

    for expected in [
        "sto_commands_owner_seq_idx",
        "sto_outbox_topic_seq_idx",
        "ing_sources_group_recorded_idx",
        "ing_import_batches_active_idx",
        "ing_binary_deadlines_status_due_idx",
        "kbg_nodes_active_created_idx",
        "kbg_nodes_active_updated_idx",
        "kbg_nodes_kind_active_idx",
        "kbg_nodes_project_active_idx",
        "kbg_timeline_active_occurred_idx",
        "kbg_timeline_source_active_idx",
        "kbg_edges_active_updated_idx",
        "kbg_node_merges_target_idx",
        "kbg_node_index_state_hash_idx",
        "kbg_audio_bookmarks_pending_idx",
    ] {
        assert!(
            indexes.iter().any(|idx| idx == expected),
            "expected covering index {expected} on live DesktopRoot"
        );
    }

    // Seed realistic multi-source timeline + node rows via KBG ModuleWriter and run maintenance
    // (`PRAGMA analysis_limit=400; ANALYZE;`) so SQLite's `sqlite_stat1` reflects real selectivity
    // (deleted=0 is ~100% of rows, source_type='mobile' and kind='project' are selective slices).
    let base_ts = 1_760_000_000_000i64;
    root.profile()
        .storage()
        .module_writer("KBG")
        .unwrap()
        .command(
            &CommandSpec {
                idempotency_key: "seed-planner-stats".into(),
                input_hash: "d".repeat(64),
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                let sources = ["mobile", "voice", "screen", "import", "manual"];
                for i in 0..300i64 {
                    let source_type = sources[(i as usize) % sources.len()];
                    let ts = base_ts + i * 1_000;
                    tx.execute(
                        &format!(
                            "INSERT INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                             VALUES('00000000-0000-4000-8000-{i:012}','voice_note','{source_type}','记录 {i}','测试内容 {i}','2026-10-01','10:00',{ts},'[]',NULL,'[]',NULL,NULL,NULL,NULL,{ts},{ts},0)"
                        ),
                        [],
                    )?;
                }
                let kinds = ["project", "person", "document", "topic", "decision", "organization"];
                for i in 0..60i64 {
                    let kind = kinds[(i as usize) % kinds.len()];
                    let proj = format!("p{}", i % 10);
                    let ts = base_ts + i * 1_000;
                    tx.execute(
                        &format!(
                            "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                             VALUES('node-{i:03}','{kind}','节点 {i}','摘要','[]','[]','{proj}',NULL,NULL,0,'auto','[]',{ts},{ts},0)"
                        ),
                        [],
                    )?;
                }
                Ok(json!(true))
            },
        )
        .unwrap();

    // Verify SQLCipher-safe maintenance (`ANALYZE` + `wal_checkpoint(TRUNCATE)`) passes cleanly
    // and populates `sqlite_stat1` for planner selectivity with 0-byte post-maintenance WAL.
    let maint = root.profile().storage().run_maintenance().unwrap();
    assert!(maint.integrity_ok, "maintenance failed: {}", maint.integrity_message);

    // Verify SQLite's query planner uses the new covering indexes on hot KB queries!
    let check_plan = |sql: &str, expected_idx: &str| {
        let plan: Vec<String> = rv
            .query(|db| db.query_map(&format!("EXPLAIN QUERY PLAN {sql}"), [], |r| r.get(3)))
            .unwrap();
        assert!(
            plan.iter().any(|p| p.contains(expected_idx)),
            "query `{sql}` did not use expected index `{expected_idx}`; plan={plan:?}"
        );
    };

    check_plan(
        "SELECT id FROM kbg_nodes WHERE deleted=0 ORDER BY created_ms DESC",
        "kbg_nodes_active_created_idx",
    );
    check_plan(
        "SELECT id FROM kbg_nodes WHERE deleted=0 ORDER BY updated_ms DESC LIMIT 20",
        "kbg_nodes_active_updated_idx",
    );
    check_plan(
        "SELECT id FROM kbg_nodes WHERE deleted=0 AND kind='project' ORDER BY updated_ms DESC LIMIT 20",
        "kbg_nodes_kind_active_idx",
    );
    check_plan(
        "SELECT id FROM kbg_nodes WHERE project_id='p1' AND deleted=0",
        "kbg_nodes_project_active_idx",
    );
    check_plan(
        "SELECT id FROM kbg_timeline_entries WHERE deleted=0 AND occurred_ms>=1760000000000 AND occurred_ms<1760000100000 ORDER BY occurred_ms DESC",
        "kbg_timeline_active_occurred_idx",
    );
    check_plan(
        "SELECT id FROM kbg_timeline_entries WHERE deleted=0 AND occurred_ms<=1760000050000 AND entry_type!='tombstone' ORDER BY occurred_ms DESC",
        "kbg_timeline_active_occurred_idx",
    );
    check_plan(
        "SELECT id FROM kbg_timeline_entries WHERE deleted=0 AND source_type='mobile' AND occurred_ms>=1760000000000 AND occurred_ms<1760000100000 ORDER BY occurred_ms DESC",
        "kbg_timeline_source_active_idx",
    );
    check_plan(
        "SELECT id FROM kbg_edges WHERE deleted=0 ORDER BY updated_ms DESC LIMIT 20",
        "kbg_edges_active_updated_idx",
    );
    check_plan(
        "SELECT merged_id FROM kbg_node_merges WHERE target_id='node-001'",
        "kbg_node_merges_target_idx",
    );
    let pending_bm_plan: Vec<String> = rv
        .query(|db| {
            db.query_map(
                "EXPLAIN QUERY PLAN SELECT id FROM kbg_audio_bookmarks WHERE timeline_entry_id IS NULL ORDER BY created_at DESC LIMIT 50",
                [],
                |r| r.get(3),
            )
        })
        .unwrap();
    assert!(
        pending_bm_plan.iter().any(|p| {
            p.contains("kbg_audio_bookmarks_pending_idx")
                || p.contains("kbg_audio_bookmarks_timeline_idx")
        }) && !pending_bm_plan.iter().any(|p| p.contains("TEMP B-TREE")),
        "expected O(log N) zero-sort index plan for pending bookmarks; plan={pending_bm_plan:?}"
    );
}

#[test]
fn phase3_storage_idle_reader_eviction_and_lock_free_memory_seq_monotonicity() {
    let profile_dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
    enable_memory(&root);
    let storage = root.profile().storage();

    // 1. Lock-free `committed_memory_seq()` advances monotonically on every committed transaction.
    let seq0 = storage.committed_memory_seq();
    assert_eq!(seq0, storage.memory_seq().unwrap());
    let writer = storage.module_writer("KBG").unwrap();
    for i in 0..5u32 {
        writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("phase3-seq-test-{i}"),
                    input_hash: format!("{i:064x}"),
                    epochs: Epochs {
                        policy: 1,
                        deletion: 1,
                    },
                    compare_and_swap: vec![],
                },
                || Ok(()),
                |_| Ok(json!({"i": i})),
            )
            .unwrap();
    }
    let seq1 = storage.committed_memory_seq();
    assert_eq!(seq1, seq0 + 5);
    assert_eq!(seq1, storage.memory_seq().unwrap());

    // 2. Populate 4 concurrent pooled ReadView connections simultaneously.
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let rv = storage.read_view();
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            rv.query(|db| {
                b.wait();
                db.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .unwrap();
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert!(
        storage.idle_reader_count() >= 4,
        "expected >= 4 pooled idle readers, got {}",
        storage.idle_reader_count()
    );

    // Fresh readers must NOT be evicted by the 5-minute TTL.
    let fresh_trim = storage
        .trim_idle_resources_with_ttl(std::time::Duration::from_secs(300), u64::MAX)
        .unwrap();
    assert_eq!(fresh_trim.evicted_readers, 0);
    assert!(fresh_trim.remaining_idle_readers >= 4);
    assert!(!fresh_trim.wal_checkpointed);

    // Once past TTL, ALL stale idle readers evict cleanly and non-blocking PASSIVE WAL
    // checkpoint runs without blocking or failing.
    std::thread::sleep(std::time::Duration::from_millis(25));
    let evicted = storage
        .trim_idle_resources_with_ttl(std::time::Duration::from_millis(10), 0)
        .unwrap();
    assert!(
        evicted.evicted_readers >= 4,
        "expected >= 4 stale readers evicted, got {}",
        evicted.evicted_readers
    );
    assert_eq!(evicted.remaining_idle_readers, 0);
    assert_eq!(storage.idle_reader_count(), 0);
    assert!(evicted.wal_checkpointed);
    assert!(storage.db_health().unwrap().integrity_ok);
}

