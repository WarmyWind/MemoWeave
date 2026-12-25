use memoweave_domain::Epochs;
use memoweave_storage::*;
use serde_json::json;
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Instant;

fn full_registry() -> MigrationRegistry {
    let mut r = MigrationRegistry::default();
    r.register(Migration {
        owner: "STO",
        version: 2,
        tables: &["sto_jobs_stub"],
        sql: "CREATE TABLE IF NOT EXISTS sto_jobs_stub(id TEXT PRIMARY KEY);",
    })
    .unwrap();
    r.register(compressed_blob_migration()).unwrap();
    r.register(hot_path_indexes_migration()).unwrap();
    r.register(Migration {
        owner: "MEM",
        version: 1,
        tables: &["mem_items"],
        sql: "CREATE TABLE mem_items(id TEXT PRIMARY KEY, tag TEXT NOT NULL, updated_ms INTEGER NOT NULL);
              CREATE INDEX mem_items_tag_idx ON mem_items(tag, updated_ms DESC);",
    })
    .unwrap();
    r.register(Migration {
        owner: "POL",
        version: 1,
        tables: &["pol_rules"],
        sql: "CREATE TABLE pol_rules(id TEXT PRIMARY KEY, body TEXT NOT NULL);",
    })
    .unwrap();
    r
}

fn spec(key: &str) -> CommandSpec {
    CommandSpec {
        idempotency_key: key.into(),
        input_hash: "b".repeat(64),
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        compare_and_swap: vec![],
    }
}

#[test]
fn prepared_statement_cache_never_leaks_authorizer_across_module_owners() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Storage::open(
        tmp.path().join("auth-cache.db"),
        DatabaseKey::from_bytes([11; 32]),
        &full_registry(),
    )
    .unwrap();
    let mem = db.module_writer("MEM").unwrap();
    let pol = db.module_writer("POL").unwrap();

    // MEM caches an INSERT and SELECT on mem_items inside its authorized transaction.
    mem.command(&spec("mem-seed-1"), || Ok(()), |tx| {
        for i in 0..5 {
            tx.execute(
                "INSERT INTO mem_items(id, tag, updated_ms) VALUES(?1, 'alpha', ?2)",
                rusqlite::params![format!("m-{i}"), i as i64],
            )?;
        }
        let cnt: i64 = tx.query_row("SELECT count(*) FROM mem_items", [], |r| r.get(0))?;
        assert_eq!(cnt, 5);
        Ok(json!({"count": cnt}))
    })
    .unwrap();

    // POL MUST NOT be able to reuse MEM's cached SELECT or INSERT statements on mem_items!
    let pol_read_err = pol.command(&spec("pol-sneak-read"), || Ok(()), |tx| {
        let _cnt: i64 = tx.query_row("SELECT count(*) FROM mem_items", [], |r| r.get(0))?;
        Ok(json!(true))
    });
    assert!(
        pol_read_err.is_err(),
        "POL must be denied reading MEM table even right after MEM cached that exact SQL"
    );

    let pol_write_err = pol.command(&spec("pol-sneak-write"), || Ok(()), |tx| {
        tx.execute(
            "INSERT INTO mem_items(id, tag, updated_ms) VALUES(?1, 'alpha', ?2)",
            rusqlite::params!["evil", 99i64],
        )?;
        Ok(json!(true))
    });
    assert!(
        pol_write_err.is_err(),
        "POL must be denied inserting into MEM table even with identical SQL string"
    );

    // Even after a panic inside MEM's callback, authorizer & statement cache reset cleanly!
    let panic_res = mem.command(&spec("mem-panic"), || Ok(()), |tx| {
        tx.execute(
            "INSERT INTO mem_items(id, tag, updated_ms) VALUES(?1, 'alpha', ?2)",
            rusqlite::params!["rolled-back", 100i64],
        )?;
        panic!("simulated failure inside domain command");
    });
    assert!(matches!(panic_res, Err(StorageError::CommandPanicked)));

    // POL can still write its own table normally and still cannot touch mem_items.
    pol.command(&spec("pol-ok"), || Ok(()), |tx| {
        tx.execute("INSERT INTO pol_rules(id, body) VALUES(?1, ?2)", ["r1", "allow"])?;
        Ok(json!(true))
    })
    .unwrap();
    let count: i64 = db
        .read_view()
        .query(|r| r.query_row("SELECT count(*) FROM mem_items", [], |row| row.get(0)))
        .unwrap();
    assert_eq!(count, 5, "rolled-back panic insert must not persist");
}

#[test]
fn background_writers_yield_cleanly_to_interactive_writers_without_starvation_or_deadlock() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(
        Storage::open(
            tmp.path().join("priority.db"),
            DatabaseKey::from_bytes([17; 32]),
            &full_registry(),
        )
        .unwrap(),
    );

    let stop = Arc::new(AtomicBool::new(false));
    let bg_done = Arc::new(AtomicUsize::new(0));
    let interactive_done = Arc::new(AtomicUsize::new(0));
    let start_barrier = Arc::new(Barrier::new(5));

    // 2 background writers doing continuous batched background writes
    let mut handles = Vec::new();
    for worker in 0..2usize {
        let w = db.module_writer("MEM").unwrap();
        let stop = stop.clone();
        let bg_done = bg_done.clone();
        let barrier = start_barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            let mut seq = 0usize;
            while !stop.load(Ordering::Acquire) && seq < 40 {
                let key = format!("bg-{worker}-{seq}");
                w.command_background(&spec(&key), || Ok(()), |tx| {
                    for j in 0..5 {
                        tx.execute(
                            "INSERT OR REPLACE INTO mem_items(id, tag, updated_ms) VALUES(?1, 'bg', ?2)",
                            rusqlite::params![format!("bg-{worker}-{seq}-{j}"), (seq * 10 + j) as i64],
                        )?;
                    }
                    Ok(json!(seq))
                })
                .unwrap();
                bg_done.fetch_add(1, Ordering::Relaxed);
                seq += 1;
            }
        }));
    }

    // 2 concurrent readers stressing ReadView pool under heavy write churn
    for _ in 0..2usize {
        let rv = db.read_view();
        let stop = stop.clone();
        let barrier = start_barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            while !stop.load(Ordering::Acquire) {
                let _ = rv.query(|c| {
                    c.query_map(
                        "SELECT id FROM mem_items WHERE tag=?1 ORDER BY updated_ms DESC LIMIT 20",
                        ["bg"],
                        |r| r.get::<_, String>(0),
                    )
                });
            }
        }));
    }

    // Main thread drives interactive writes
    start_barrier.wait();
    let started = Instant::now();
    let iw = db.module_writer("MEM").unwrap();
    for i in 0..20usize {
        iw.command(&spec(&format!("interactive-{i}")), || Ok(()), |tx| {
            tx.execute(
                "INSERT INTO mem_items(id, tag, updated_ms) VALUES(?1, 'interactive', ?2)",
                rusqlite::params![format!("int-{i}"), 10_000 + i as i64],
            )?;
            Ok(json!(i))
        })
        .unwrap();
        interactive_done.fetch_add(1, Ordering::Relaxed);
    }
    let interactive_elapsed = started.elapsed();

    stop.store(true, Ordering::Release);
    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(interactive_done.load(Ordering::Relaxed), 20);
    assert!(
        bg_done.load(Ordering::Relaxed) > 0,
        "background writers must make progress and never starve"
    );
    let telem = db.write_telemetry();
    assert_eq!(telem.interactive_commits, 20);
    assert_eq!(telem.background_commits, bg_done.load(Ordering::Relaxed) as u64);

    // Passive checkpoint succeeds non-blockingly and integrity passes cleanly
    let cp = db.passive_checkpoint().unwrap();
    assert!(cp.log_frames >= 0);
    let health = db.db_health().unwrap();
    assert!(health.integrity_ok, "db integrity: {}", health.integrity_message);
    println!(
        "STORAGE_STRESS interactive_20_ms={} bg_commits={} bg_yields={} passive_checkpoints={}",
        interactive_elapsed.as_millis(),
        telem.background_commits,
        telem.background_yields,
        db.write_telemetry().passive_checkpoints
    );
}

#[test]
fn multi_version_sto_upgrade_and_covering_indexes_are_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("upgrade.db");

    // Step 1: Open with baseline v1 only and seed commands + outbox
    let base_reg = MigrationRegistry::default();
    let base_db = Storage::open(&db_path, DatabaseKey::from_bytes([23; 32]), &base_reg).unwrap();
    base_db
        .module_writer("STO")
        .unwrap()
        .command(&spec("legacy-sto-1"), || Ok(()), |tx| {
            tx.emit("sto.test", json!({"v": 1}))?;
            Ok(json!({"ok": true}))
        })
        .unwrap();
    drop(base_db);

    // Step 2: Jump directly from STO v1 -> v4 in one open (multi-version jump)
    let upgraded = Storage::open(&db_path, DatabaseKey::from_bytes([23; 32]), &full_registry()).unwrap();
    let indexes: Vec<String> = upgraded
        .read_view()
        .query(|db| {
            db.query_map(
                "SELECT name FROM sqlite_master WHERE type='index' AND name LIKE 'sto_%' ORDER BY name",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(indexes.contains(&"sto_commands_owner_seq_idx".to_owned()));
    assert!(indexes.contains(&"sto_outbox_topic_seq_idx".to_owned()));

    // Verify existing v1 data survived untouched and query planner uses the new index
    let plan: Vec<String> = upgraded
        .read_view()
        .query(|db| {
            db.query_map(
                "EXPLAIN QUERY PLAN SELECT command_key FROM sto_commands WHERE owner='STO' ORDER BY memory_seq DESC",
                [],
                |r| r.get(3),
            )
        })
        .unwrap();
    assert!(
        plan.iter().any(|p| p.contains("sto_commands_owner_seq_idx")),
        "expected query plan to use covering index, got: {plan:?}"
    );
    drop(upgraded);

    // Step 3: Re-open idempotently with same full registry
    let reopened = Storage::open(&db_path, DatabaseKey::from_bytes([23; 32]), &full_registry()).unwrap();
    assert_eq!(reopened.memory_seq().unwrap(), 1);
}
