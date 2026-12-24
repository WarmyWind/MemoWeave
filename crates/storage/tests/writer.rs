use memoweave_domain::Epochs;
use memoweave_storage::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn database(path: &std::path::Path) -> Storage {
    let mut r = MigrationRegistry::default();
    r.register(Migration {
        owner: "MEM",
        version: 1,
        tables: &["mem_results"],
        sql: "CREATE TABLE mem_results(id TEXT PRIMARY KEY,body TEXT NOT NULL);",
    })
    .unwrap();
    r.register(Migration {
        owner: "POL",
        version: 1,
        tables: &["pol_grants"],
        sql: "CREATE TABLE pol_grants(id TEXT PRIMARY KEY);",
    })
    .unwrap();
    Storage::open(path, DatabaseKey::from_bytes([9; 32]), &r).unwrap()
}
fn spec(key: &str) -> CommandSpec {
    CommandSpec {
        idempotency_key: key.into(),
        input_hash: "a".repeat(64),
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        compare_and_swap: vec![],
    }
}

#[test]
fn restored_revision_seeds_the_module_writer_without_overwriting_existing_history() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("restore.db"));
    let writer = db.module_writer("MEM").unwrap();
    let seed = InitialRevision {
        entity_key: "source:archived".into(),
        revision: 5,
    };
    let seeds = [seed];
    let input = spec("restore");
    let restored = writer
        .restore_command(&input, &seeds, || Ok(()), |_| Ok(json!(5)))
        .unwrap();
    assert_eq!(restored.memory_seq, 1);
    assert!(
        writer
            .restore_command(
                &input,
                &seeds,
                || Ok(()),
                |_| panic!("replay must not write")
            )
            .unwrap()
            .replayed
    );
    assert!(matches!(
        writer.restore_command(
            &spec("other-restore"),
            &seeds,
            || Ok(()),
            |_| panic!("never overwrite")
        ),
        Err(StorageError::Conflict)
    ));
    let mut next = spec("next-edit");
    next.compare_and_swap.push(CompareAndSwap {
        entity_key: "source:archived".into(),
        expected_revision: 5,
    });
    assert_eq!(
        writer
            .command(&next, || Ok(()), |_| Ok(json!(6)))
            .unwrap()
            .memory_seq,
        2
    );
}

#[test]
fn reused_read_connections_stay_read_only_and_observe_new_commits() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("read-pool.db"));
    let read = db.read_view();
    for n in 0..12 {
        db.module_writer("MEM")
            .unwrap()
            .command(
                &spec(&format!("pool-write-{n}")),
                || Ok(()),
                |tx| {
                    tx.execute(
                        "INSERT INTO mem_results VALUES(?1,'value')",
                        [format!("{n}")],
                    )?;
                    Ok(json!(true))
                },
            )
            .unwrap();
        let count: i64 = read
            .query(|c| c.query_row("SELECT count(*) FROM mem_results", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(count, n + 1);
        for sql in [
            "DELETE FROM mem_results",
            "PRAGMA query_only=OFF",
            "CREATE TEMP TABLE forbidden(id)",
            "SELECT load_extension('not-a-library')",
        ] {
            assert!(
                read.query(|c| c.query_row(sql, [], |r| r.get::<_, String>(0)))
                    .is_err(),
                "{sql}"
            );
        }
    }
    assert_eq!(db.invalidate_read_cache().unwrap(), 1);
    assert_eq!(
        read.query(
            |c| c.query_row("SELECT count(*) FROM mem_results", [], |r| r
                .get::<_, i64>(0))
        )
        .unwrap(),
        12
    );
}

#[test]
fn nested_queries_and_cache_invalidation_do_not_deadlock_or_reuse_an_old_generation() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("nested-pool.db"));
    let read = db.read_view();
    read.query(|c| {
        assert_eq!(db.invalidate_read_cache().unwrap(), 0);
        let nested = read
            .query(|nested| nested.query_row("SELECT 19", [], |r| r.get::<_, i64>(0)))
            .unwrap();
        assert_eq!(nested, 19);
        assert_eq!(c.query_row("SELECT 23", [], |r| r.get::<_, i64>(0))?, 23);
        Ok(())
    })
    .unwrap();
    // Only the nested query belongs to the new generation; outer lease was discarded.
    assert_eq!(db.invalidate_read_cache().unwrap(), 1);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _: Result<()> = read.query(|_| panic!("controlled reader callback panic"));
    }));
    assert!(failed.is_err());
    assert_eq!(db.invalidate_read_cache().unwrap(), 0);
    assert_eq!(
        read.query(|c| c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        1
    );
}

#[test]
fn fts_data_version_exception_keeps_all_other_pragmas_and_ownership_restricted() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("fts-permissions.db"));
    assert!(
        db.read_view()
            .query(|c| c.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0)))
            .is_ok()
    );
    for sql in [
        "PRAGMA data_version=2",
        "PRAGMA user_version",
        "PRAGMA writable_schema=ON",
        "PRAGMA query_only=OFF",
    ] {
        assert!(
            db.read_view()
                .query(|c| c.query_row(sql, [], |r| r.get::<_, i64>(0)))
                .is_err(),
            "{sql}"
        );
        assert!(
            db.module_writer("MEM")
                .unwrap()
                .command(
                    &spec(sql),
                    || Ok(()),
                    |tx| {
                        tx.execute(sql, [])?;
                        Ok(json!(true))
                    }
                )
                .is_err(),
            "{sql}"
        );
    }
    assert!(
        db.module_writer("MEM")
            .unwrap()
            .command(
                &spec("fts-cross-owner"),
                || Ok(()),
                |tx| {
                    tx.execute("INSERT INTO pol_grants VALUES('forbidden')", [])?;
                    Ok(json!(true))
                }
            )
            .is_err()
    );
    assert_eq!(db.memory_seq().unwrap(), 0);
}

#[test]
fn commit_guards_can_read_committed_external_dependencies_without_writer_reentry() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("guard-read.db"));
    db.module_writer("POL")
        .unwrap()
        .command(
            &spec("grant"),
            || Ok(()),
            |tx| {
                tx.execute("INSERT INTO pol_grants VALUES('allowed')", [])?;
                Ok(json!(true))
            },
        )
        .unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    db.module_writer("MEM")
        .unwrap()
        .command(
            &spec("bounded-read-guard"),
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                let count = db.read_view().query(|c| {
                    c.query_row("SELECT count(*) FROM pol_grants", [], |r| {
                        r.get::<_, i64>(0)
                    })
                })?;
                if count == 1 {
                    Ok(())
                } else {
                    Err(StorageError::Conflict)
                }
            },
            |tx| {
                tx.execute("INSERT INTO mem_results VALUES('safe','body')", [])?;
                Ok(json!(true))
            },
        )
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn concurrent_readers_have_a_bounded_idle_cache_and_no_permission_or_data_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(database(&tmp.path().join("concurrent-readers.db")));
    let barrier = Arc::new(std::sync::Barrier::new(16));
    let threads: Vec<_> = (0..16)
        .map(|_| {
            let db = db.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                db.read_view()
                    .query(|c| {
                        barrier.wait();
                        c.query_row("SELECT 7", [], |r| r.get::<_, i64>(0))
                    })
                    .unwrap()
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 7);
    }
    let idle = db.invalidate_read_cache().unwrap();
    assert!((1..=8).contains(&idle));
}

#[test]
fn one_hundred_concurrent_commands_replay_to_twenty_unique_commits() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(database(&tmp.path().join("main.db")));
    let threads: Vec<_> = (0..100)
        .map(|i| {
            let db = db.clone();
            std::thread::spawn(move || {
                let key = format!("job-{}", i % 20);
                db.module_writer("MEM")
                    .unwrap()
                    .command(
                        &spec(&key),
                        || Ok(()),
                        |tx| {
                            tx.execute(
                                "INSERT INTO mem_results VALUES(?1,?2)",
                                rusqlite::params![key, "body"],
                            )?;
                            tx.emit("memory.changed", json!({"id":key}))?;
                            Ok(json!({"id":key}))
                        },
                    )
                    .unwrap()
            })
        })
        .collect();
    let receipts: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let mut commits: Vec<_> = receipts
        .iter()
        .filter(|r| !r.replayed)
        .map(|r| r.memory_seq)
        .collect();
    commits.sort_unstable();
    assert_eq!(commits, (1..=20).collect::<Vec<_>>());
    assert_eq!(db.memory_seq().unwrap(), 20);
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM mem_results", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        20
    );
    assert_eq!(db.pending_outbox("consumer-a", 100).unwrap().len(), 20);
    let event = db.pending_outbox("consumer-a", 1).unwrap().remove(0);
    db.acknowledge_outbox("consumer-a", &event.event_key)
        .unwrap();
    db.acknowledge_outbox("consumer-a", &event.event_key)
        .unwrap();
    assert_eq!(db.pending_outbox("consumer-a", 100).unwrap().len(), 19);
    assert_eq!(db.pending_outbox("consumer-b", 100).unwrap().len(), 20);
}

#[test]
fn topic_outbox_pages_past_unacknowledged_events_at_the_same_sequence() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("outbox.db"));
    let writer = db.module_writer("MEM").unwrap();
    writer
        .command(
            &spec("one"),
            || Ok(()),
            |tx| {
                tx.emit("memory.changed", json!(1))?;
                tx.emit("unrelated.changed", json!(2))?;
                tx.emit("memory.changed", json!(3))?;
                Ok(json!({}))
            },
        )
        .unwrap();
    writer
        .command(
            &spec("two"),
            || Ok(()),
            |tx| {
                tx.emit("memory.changed", json!(4))?;
                Ok(json!({}))
            },
        )
        .unwrap();
    let first = db
        .pending_outbox_topic("tasks", "memory.changed", None, 1)
        .unwrap()
        .remove(0);
    assert_eq!(first.payload, json!(1));
    let second = db
        .pending_outbox_topic("tasks", "memory.changed", Some(&first), 1)
        .unwrap()
        .remove(0);
    assert_eq!(second.payload, json!(3));
    assert_eq!(second.memory_seq, first.memory_seq);
    db.acknowledge_outbox("tasks", &second.event_key).unwrap();
    let last = db
        .pending_outbox_topic("tasks", "memory.changed", Some(&second), 1)
        .unwrap()
        .remove(0);
    assert_eq!(last.payload, json!(4));
    let still_pending = db
        .pending_outbox_topic("tasks", "memory.changed", None, 20)
        .unwrap();
    assert_eq!(
        still_pending
            .iter()
            .map(|event| &event.payload)
            .collect::<Vec<_>>(),
        [&json!(1), &json!(4)]
    );
    assert_eq!(db.pending_outbox("another-consumer", 20).unwrap().len(), 4);
}

#[test]
fn stale_revision_changed_input_and_cross_owner_sql_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let mut one = spec("one");
    one.compare_and_swap = vec![CompareAndSwap {
        entity_key: "fact-a".into(),
        expected_revision: 0,
    }];
    db.module_writer("MEM")
        .unwrap()
        .command(&one, || Ok(()), |_| Ok(json!(1)))
        .unwrap();
    let mut two = one.clone();
    two.idempotency_key = "two".into();
    assert!(matches!(
        db.module_writer("MEM")
            .unwrap()
            .command(&two, || Ok(()), |_| Ok(json!(2))),
        Err(StorageError::Conflict)
    ));
    one.input_hash = "b".repeat(64);
    assert!(matches!(
        db.module_writer("MEM")
            .unwrap()
            .command(&one, || Ok(()), |_| Ok(json!(2))),
        Err(StorageError::Conflict)
    ));
    assert!(
        db.module_writer("MEM")
            .unwrap()
            .command(
                &spec("cross-owner"),
                || Ok(()),
                |tx| {
                    tx.execute("INSERT INTO pol_grants VALUES('bad')", [])?;
                    Ok(json!(true))
                }
            )
            .is_err()
    );
    assert_eq!(db.memory_seq().unwrap(), 1);
}

#[test]
fn failed_business_and_commit_guard_roll_back_body_and_outbox() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    let allowed = AtomicBool::new(true);
    let result = db.module_writer("MEM").unwrap().command(
        &spec("revoked"),
        || {
            if allowed.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(StorageError::Rejected("revoked".into()))
            }
        },
        |tx| {
            tx.execute("INSERT INTO mem_results VALUES('one','body')", [])?;
            tx.emit("memory.changed", json!(1))?;
            allowed.store(false, Ordering::SeqCst);
            Ok(json!(1))
        },
    );
    assert!(result.is_err());
    assert_eq!(db.memory_seq().unwrap(), 0);
    assert!(db.pending_outbox("c", 10).unwrap().is_empty());
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM mem_results", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
}

#[test]
fn a_command_replay_cannot_cross_the_bound_module() {
    let tmp = tempfile::tempdir().unwrap();
    let db = database(&tmp.path().join("main.db"));
    db.module_writer("MEM")
        .unwrap()
        .command(&spec("same-key"), || Ok(()), |_| Ok(json!("private")))
        .unwrap();
    assert!(matches!(
        db.module_writer("POL").unwrap().command(
            &spec("same-key"),
            || Ok(()),
            |_| Ok(json!("other"))
        ),
        Err(StorageError::Conflict)
    ));
}

#[cfg(feature = "fault-injection")]
#[test]
fn crash_child() {
    let Ok(path) = std::env::var("MEMOWEAVE_CRASH_DATABASE") else {
        return;
    };
    let db = database(std::path::Path::new(&path));
    db.module_writer("MEM")
        .unwrap()
        .command(
            &spec("crash-command"),
            || Ok(()),
            |tx| {
                let body = "x".repeat(8 << 20);
                tx.execute("INSERT INTO mem_results VALUES('crash-row',?1)", [body])?;
                tx.emit("memory.changed", json!({"id":"crash-row"}))?;
                Ok(json!("committed"))
            },
        )
        .unwrap();
}

#[cfg(feature = "fault-injection")]
#[test]
fn actual_process_death_preserves_transaction_and_replay_boundaries() {
    for point in ["after_body", "before_commit", "after_commit"] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("main.db");
        drop(database(&path));
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_child", "--nocapture"])
            .env("MEMOWEAVE_CRASH_DATABASE", &path)
            .env("MEMOWEAVE_STORAGE_FAILPOINT", point)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(71),
            "{point}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let db = database(&path);
        let count = db
            .read_view()
            .query(|c| {
                c.query_row("SELECT count(*) FROM mem_results", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .unwrap();
        let expected = if point == "after_commit" { 1 } else { 0 };
        assert_eq!(count, expected, "{point}");
        assert_eq!(
            db.pending_outbox("consumer", 10).unwrap().len(),
            expected as usize,
            "{point}"
        );
        if expected == 1 {
            let replay = db
                .module_writer("MEM")
                .unwrap()
                .command(
                    &spec("crash-command"),
                    || Ok(()),
                    |_| panic!("must not repeat committed business"),
                )
                .unwrap();
            assert!(replay.replayed);
        }
    }
}
