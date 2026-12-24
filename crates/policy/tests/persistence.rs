use chrono::{TimeZone, Utc};
use memoweave_domain::*;
use memoweave_policy::*;
use memoweave_storage::*;
use std::collections::BTreeSet;
use std::sync::{Arc, mpsc};
use std::time::Duration;
fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 13, 0, 0, 0).unwrap()
}
fn open(path: &std::path::Path) -> (Storage, PolicyService) {
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_policy::migration()).unwrap();
    registry
        .register(memoweave_policy::journal_migration())
        .unwrap();
    registry
        .register(Migration {
            owner: "MEM",
            version: 1,
            tables: &["mem_proposals"],
            sql: "CREATE TABLE mem_proposals(id TEXT PRIMARY KEY,body TEXT NOT NULL);",
        })
        .unwrap();
    let db = Storage::open(path, DatabaseKey::from_bytes([5; 32]), &registry).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(77), [5; 32]);
    let journal = key
        .protected_document(path.with_extension("policy.mwd"), "POL-intents")
        .unwrap();
    let service =
        PolicyService::open(db.module_writer("POL").unwrap(), db.read_view(), journal).unwrap();
    (db, service)
}
fn resource() -> Resource {
    Resource {
        channel: Channel::Microphone,
        id: "pc-mic".into(),
    }
}
fn grant() -> Grant {
    Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: BTreeSet::from([resource()]),
        purposes: BTreeSet::from(["work".into()]),
        use_scope: UseScope::LongTerm,
        external_providers: BTreeSet::new(),
        expires_at: None,
        revoked: false,
    }
}
fn query(epochs: Epochs) -> ScopeQuery {
    ScopeQuery {
        stage: Stage::QueryDisplay,
        resource: resource(),
        purpose: "work".into(),
        use_scope: UseScope::LongTerm,
        route: DataRoute::LocalProcess,
        epochs,
    }
}

#[test]
fn global_stop_preference_survives_grant_changes_and_rejects_stale_or_conflicting_versions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("main.db");
    let (database, service) = open(&path);
    let authority_before = service.cache_stamp().unwrap();
    assert_eq!(service.global_stop().unwrap(), None);
    let stopped = GlobalStopPreference {
        version: 1,
        blocked: true,
    };
    service.persist_global_stop(stopped).unwrap();
    let sequence = database.memory_seq().unwrap();
    service.persist_global_stop(stopped).unwrap();
    assert_eq!(service.cache_stamp().unwrap(), authority_before);
    assert_eq!(database.memory_seq().unwrap(), sequence);

    for preference in [
        GlobalStopPreference {
            version: 0,
            blocked: false,
        },
        GlobalStopPreference {
            version: 1,
            blocked: false,
        },
    ] {
        assert!(matches!(
            service.persist_global_stop(preference),
            Err(PolicyError::Conflict)
        ));
    }
    assert_eq!(service.global_stop().unwrap(), Some(stopped));

    let memory = grant();
    service
        .replace_grants(1, vec![memory.clone()], "independent-grant")
        .unwrap();
    drop(service);
    drop(database);
    let (_, reopened) = open(&path);
    assert_eq!(reopened.global_stop().unwrap(), Some(stopped));
    assert_eq!(reopened.snapshot().unwrap().grants, vec![memory]);
}

#[test]
fn terminal_journal_keeps_the_checked_controls_and_denies_reopening_the_writer() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("main.db");
    let (database, service) = open(&path);
    service
        .replace_grants(1, vec![grant()], "checked-grant")
        .unwrap();
    service
        .persist_global_stop(GlobalStopPreference {
            version: 3,
            blocked: true,
        })
        .unwrap();
    let checkpoint = service.control_journal_checkpoint().unwrap();
    let sequence = database.memory_seq().unwrap();
    drop(service);

    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(77), [5; 32]);
    let doc = key
        .protected_document(path.with_extension("policy.mwd"), "POL-intents")
        .unwrap();
    let previous = doc.read().unwrap().unwrap();
    let receipt = b"fixture handoff receipt";
    assert!(matches!(
        seal_primary_retirement(&doc, &"ab".repeat(32), receipt),
        Err(PolicyError::Conflict)
    ));
    assert_eq!(doc.read().unwrap().unwrap(), previous);
    seal_primary_retirement(&doc, &checkpoint.sha256, receipt).unwrap();
    assert_eq!(
        primary_retirement(&doc).unwrap().as_deref(),
        Some(receipt.as_slice())
    );
    let terminal: serde_json::Value =
        serde_json::from_slice(&doc.read().unwrap().unwrap()).unwrap();
    assert_eq!(
        terminal["previous"],
        serde_json::from_slice::<serde_json::Value>(&previous).unwrap()
    );
    assert!(matches!(
        PolicyService::open(
            database.module_writer("POL").unwrap(),
            database.read_view(),
            doc
        ),
        Err(PolicyError::InvalidLedger)
    ));
    assert_eq!(database.memory_seq().unwrap(), sequence);
}

#[test]
fn revoked_work_is_denied_at_start_and_commit_even_when_queued_earlier() {
    let tmp = tempfile::tempdir().unwrap();
    let (_db, service) = open(&tmp.path().join("main.db"));
    let g = grant();
    let first = service.replace_grants(1, vec![g.clone()], "grant").unwrap();
    let queued = query(first);
    assert!(service.decide(&queued, now()).unwrap().allowed);
    let mut revoked = g;
    revoked.revoked = true;
    service.replace_grants(2, vec![revoked], "revoke").unwrap();
    assert!(!service.decide(&queued, now()).unwrap().allowed);
    assert!(!service.revalidate(&queued, now()).unwrap().allowed);
    let start_check = service.revalidate(&queued, now()).unwrap();
    let commit_check = service.revalidate(&queued, now()).unwrap();
    assert!(!start_check.allowed && !commit_check.allowed);
}

#[test]
fn unrelated_change_can_revalidate_retained_source_and_stopping_capture_preserves_history() {
    let tmp = tempfile::tempdir().unwrap();
    let (_db, service) = open(&tmp.path().join("main.db"));
    let memory = grant();
    let first = service
        .replace_grants(1, vec![memory.clone()], "grant")
        .unwrap();
    let old = query(first);
    let mut unrelated = grant();
    unrelated.permission = Permission::Perception;
    service
        .replace_grants(2, vec![memory.clone(), unrelated], "capture")
        .unwrap();
    assert!(service.revalidate(&old, now()).unwrap().allowed);
    service
        .replace_grants(3, vec![memory], "stop-future-capture")
        .unwrap();
    assert!(service.revalidate(&old, now()).unwrap().allowed);
    service.replace_grants(4, vec![], "disable-memory").unwrap();
    assert!(!service.revalidate(&old, now()).unwrap().allowed);
}

#[test]
fn current_batch_keeps_one_epoch_and_preserves_each_resource_purpose_run_and_route() {
    let tmp = tempfile::tempdir().unwrap();
    let (_db, service) = open(&tmp.path().join("main.db"));
    let memory = grant();
    let mut capture = grant();
    capture.permission = Permission::Perception;
    let first = service
        .replace_grants(1, vec![memory.clone(), capture.clone()], "initial")
        .unwrap();
    let old = query(first);
    let mut audio = old.clone();
    audio.stage = Stage::Capture;
    let mut unrelated = grant();
    unrelated.resources = BTreeSet::from([Resource {
        channel: Channel::File,
        id: "unrelated".into(),
    }]);
    let current = service
        .replace_grants(2, vec![memory.clone(), capture, unrelated], "unrelated")
        .unwrap();
    let allowed = service
        .revalidate_all(&[old.clone(), audio.clone()], now())
        .unwrap();
    assert!(allowed.iter().all(|d| d.allowed && d.epochs == current));
    for changed in 0..3 {
        let mut wrong = old.clone();
        match changed {
            0 => wrong.resource.id = "not-the-granted-source".into(),
            1 => wrong.purpose = "not-the-granted-purpose".into(),
            _ => {
                wrong.route = DataRoute::External {
                    provider_id: "not-approved".into(),
                }
            }
        }
        let decisions = service
            .revalidate_all(&[old.clone(), wrong], now())
            .unwrap();
        assert!(decisions[0].allowed && !decisions[1].allowed);
        assert_eq!(decisions[0].epochs, decisions[1].epochs);
    }
    let mut scoped = grant();
    scoped.resources = BTreeSet::from([Resource {
        channel: Channel::Microphone,
        id: "run-specific-resource".into(),
    }]);
    scoped.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let mut right = old.clone();
    right.resource = scoped.resources.iter().next().unwrap().clone();
    right.use_scope = scoped.use_scope.clone();
    let mut wrong_run = right.clone();
    wrong_run.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    service
        .replace_grants(3, vec![memory, scoped], "stop-capture-only")
        .unwrap();
    let denied = service.revalidate_all(&[old, audio], now()).unwrap();
    assert!(denied[0].allowed && !denied[1].allowed);
    let runs = service.revalidate_all(&[right, wrong_run], now()).unwrap();
    assert!(runs[0].allowed && !runs[1].allowed);
    assert!(service.revalidate_all(&[], now()).is_err());
}
#[test]
fn actual_lif_epoch_adoption_invalidates_old_work_preserves_grants_and_is_durable() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let (db, service) = open(&path);
    let g = grant();
    let old = service.replace_grants(1, vec![g.clone()], "grant").unwrap();
    let queued = query(old.clone());
    let stamp = service.cache_stamp().unwrap();
    let events = service.subscribe().unwrap();
    let adopted = service.adopt_deletion_epoch(4).unwrap();
    assert_eq!(
        adopted,
        Epochs {
            policy: old.policy,
            deletion: 4
        }
    );
    assert!(!service.cache_is_current(&stamp));
    assert!(!service.decide(&queued, now()).unwrap().allowed);
    assert!(
        service
            .decide(&query(adopted.clone()), now())
            .unwrap()
            .allowed
    );
    assert_eq!(service.snapshot().unwrap().grants, vec![g.clone()]);
    assert_eq!(
        events
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .stamp
            .epochs
            .deletion,
        4
    );
    let seq = db.memory_seq().unwrap();
    service.adopt_deletion_epoch(4).unwrap();
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert!(service.adopt_deletion_epoch(3).is_err());
    assert!(service.adopt_deletion_epoch(0).is_err());
    assert!(service.adopt_deletion_epoch(MAX_WIRE_INTEGER + 1).is_err());
    assert_eq!(db.memory_seq().unwrap(), seq);
    drop(service);
    drop(db);
    let (_, cold) = open(&path);
    assert_eq!(cold.snapshot().unwrap().epochs, adopted);
    assert_eq!(cold.snapshot().unwrap().grants, vec![g]);
    assert!(!cold.decide(&queued, now()).unwrap().allowed);
}
#[test]
fn deletion_epoch_adoption_never_creates_a_missing_grant() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, service) = open(&tmp.path().join("main.db"));
    let epochs = service.adopt_deletion_epoch(2).unwrap();
    assert!(!service.decide(&query(epochs), now()).unwrap().allowed);
    assert!(service.snapshot().unwrap().grants.is_empty());
}
#[test]
fn failed_deletion_epoch_journal_write_stays_restricted_and_recovers_the_same_target() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let (_, service) = open(&path);
    let g = grant();
    let old = service.replace_grants(1, vec![g.clone()], "grant").unwrap();
    let journal = path.with_extension("policy.mwd");
    let backup = path.with_extension("policy-backup.mwd");
    std::fs::rename(&journal, &backup).unwrap();
    std::fs::create_dir(&journal).unwrap();
    assert!(service.adopt_deletion_epoch(2).is_err());
    assert!(service.snapshot().unwrap().grants.is_empty());
    assert!(!service.decide(&query(old.clone()), now()).unwrap().allowed);
    assert!(matches!(
        service.replace_grants(old.policy, vec![g.clone()], "during-pending"),
        Err(PolicyError::Pending)
    ));
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&backup, &journal).unwrap();
    service.recover_pending().unwrap();
    assert_eq!(
        service.snapshot().unwrap().epochs,
        Epochs {
            policy: old.policy,
            deletion: 2
        }
    );
    assert_eq!(service.snapshot().unwrap().grants, vec![g]);
    assert!(!service.decide(&query(old), now()).unwrap().allowed);
}

#[test]
fn persisted_policy_and_target_controls_survive_restart_without_green_state() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let (db, service) = open(&path);
    let epochs = service.replace_grants(1, vec![grant()], "grant").unwrap();
    let mut controls = ControlBook::default();
    controls.register("pc", true).unwrap();
    let intent = controls.issue("pc", DesiredState::Active, 0).unwrap();
    controls
        .acknowledge(
            ControlAck {
                controller_boot: intent.controller_boot,
                source_id: "pc".into(),
                version: intent.version,
                observed: ObservedState::Active,
                error_key: None,
            },
            1,
        )
        .unwrap();
    service
        .save_controls(&controls.all_sources().cloned().collect::<Vec<_>>(), "save")
        .unwrap();
    drop(service);
    drop(db);
    let (_db, service) = open(&path);
    assert!(service.decide(&query(epochs), now()).unwrap().allowed);
    let restored = service.restore_controls().unwrap();
    assert_eq!(restored.source("pc").unwrap().desired, DesiredState::Active);
    assert!(!restored.source("pc").unwrap().confirmed_active(2));
}

#[test]
fn restrictive_gate_and_cache_invalidation_do_not_wait_for_the_database_writer() {
    let tmp = tempfile::tempdir().unwrap();
    let (db, service) = open(&tmp.path().join("main.db"));
    let db = Arc::new(db);
    let service = Arc::new(service);
    let g = grant();
    let epoch = service.replace_grants(1, vec![g], "grant").unwrap();
    let q = query(epoch);
    let cached = service.cache_stamp().unwrap();
    let changes = service.subscribe().unwrap();
    let (entered, entry) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let writer = db.module_writer("STO").unwrap();
    let hold = std::thread::spawn(move || {
        writer
            .command(
                &CommandSpec {
                    idempotency_key: "hold-writer".into(),
                    input_hash: "a".repeat(64),
                    epochs: Epochs {
                        policy: 2,
                        deletion: 1,
                    },
                    compare_and_swap: vec![],
                },
                || Ok(()),
                |_| {
                    entered.send(()).unwrap();
                    blocked.recv().unwrap();
                    Ok(serde_json::json!(true))
                },
            )
            .unwrap()
    });
    entry.recv_timeout(Duration::from_secs(2)).unwrap();
    let copy = service.clone();
    let revoke = std::thread::spawn(move || copy.replace_grants(2, vec![], "revoke").unwrap());
    let event = changes.recv_timeout(Duration::from_millis(500)).unwrap();
    assert!(event.pending);
    assert!(!service.cache_is_current(&cached));
    assert!(!service.revalidate(&q, now()).unwrap().allowed);
    release.send(()).unwrap();
    hold.join().unwrap();
    revoke.join().unwrap();
    assert!(!service.revalidate(&q, now()).unwrap().allowed);
}

#[test]
fn old_controls_and_old_cached_decisions_do_not_survive_new_intents_or_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let (db, service) = open(&path);
    let mut book = ControlBook::default();
    book.register("pc", true).unwrap();
    book.issue("pc", DesiredState::Paused, 0).unwrap();
    let old = book.all_sources().cloned().collect::<Vec<_>>();
    book.issue("pc", DesiredState::Active, 1).unwrap();
    service
        .save_controls(&book.all_sources().cloned().collect::<Vec<_>>(), "new")
        .unwrap();
    service.save_controls(&old, "old").unwrap();
    assert_eq!(
        service
            .restore_controls()
            .unwrap()
            .source("pc")
            .unwrap()
            .desired,
        DesiredState::Active
    );
    let cached = service.cache_stamp().unwrap();
    drop(service);
    drop(db);
    let (_db, service) = open(&path);
    assert!(!service.cache_is_current(&cached));
}

#[test]
fn policy_crash_child() {
    let Ok(path) = std::env::var("MEMOWEAVE_POLICY_CRASH_PATH") else {
        return;
    };
    let (_db, service) = open(std::path::Path::new(&path));
    let g = grant();
    service.replace_grants(1, vec![g], "grant").unwrap();
    if std::env::var("MEMOWEAVE_POLICY_CRASH_STAGE").as_deref() == Ok("durable-intent") {
        let changes = service.subscribe().unwrap();
        let service = Arc::new(service);
        let copy = service.clone();
        // Hold the database so revocation can only complete its independent encrypted intent write.
        let writer = _db.module_writer("STO").unwrap();
        let (entered, entry) = mpsc::channel();
        std::thread::spawn(move || {
            writer
                .command(
                    &CommandSpec {
                        idempotency_key: "blocked".into(),
                        input_hash: "a".repeat(64),
                        epochs: Epochs {
                            policy: 2,
                            deletion: 1,
                        },
                        compare_and_swap: vec![],
                    },
                    || Ok(()),
                    |_| {
                        entered.send(()).unwrap();
                        std::thread::park();
                        Ok(serde_json::json!(true))
                    },
                )
                .unwrap()
        });
        entry.recv().unwrap();
        std::thread::spawn(move || copy.replace_grants(2, vec![], "revoke").unwrap());
        // First event closes gates; second publishes the now-durable new authority epoch.
        changes.recv().unwrap();
        let durable = changes.recv().unwrap();
        assert_eq!(durable.stamp.epochs.policy, 3);
    }
    std::process::exit(73);
}

#[test]
fn process_death_recovers_committed_grants_and_durable_revocation_before_database_commit() {
    for stage in ["committed", "durable-intent"] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("main.db");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "policy_crash_child", "--nocapture"])
            .env("MEMOWEAVE_POLICY_CRASH_PATH", &path)
            .env("MEMOWEAVE_POLICY_CRASH_STAGE", stage)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(73),
            "{stage}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let (_db, service) = open(&path);
        let expected = stage == "committed";
        assert_eq!(
            service
                .revalidate(
                    &query(Epochs {
                        policy: 1,
                        deletion: 1
                    }),
                    now()
                )
                .unwrap()
                .allowed,
            expected
        );
        assert_eq!(
            service.snapshot().unwrap().epochs.policy,
            if expected { 2 } else { 3 }
        );
    }
}

#[test]
fn a_late_memory_result_cannot_commit_after_revoke_closes_the_gate() {
    let tmp = tempfile::tempdir().unwrap();
    let (db, service) = open(&tmp.path().join("main.db"));
    let db = Arc::new(db);
    let service = Arc::new(service);
    let epoch = service.replace_grants(1, vec![grant()], "grant").unwrap();
    let queued = query(epoch.clone());
    let (entered, entry) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let writer = db.module_writer("MEM").unwrap();
    let policy = service.clone();
    let result = std::thread::spawn(move || {
        writer.command(
            &CommandSpec {
                idempotency_key: "late-model-result".into(),
                input_hash: "b".repeat(64),
                epochs: epoch,
                compare_and_swap: vec![],
            },
            || {
                if policy
                    .revalidate(&queued, now())
                    .map_err(|_| StorageError::Rejected("policy unavailable".into()))?
                    .allowed
                {
                    Ok(())
                } else {
                    Err(StorageError::Rejected("revoked".into()))
                }
            },
            |tx| {
                tx.execute("INSERT INTO mem_proposals VALUES('one','candidate')", [])?;
                tx.emit("memory.proposed", serde_json::json!({"id":"one"}))?;
                entered.send(()).unwrap();
                wait.recv().unwrap();
                Ok(serde_json::json!(true))
            },
        )
    });
    entry.recv_timeout(Duration::from_secs(2)).unwrap();
    let changes = service.subscribe().unwrap();
    let policy = service.clone();
    let revoke = std::thread::spawn(move || policy.replace_grants(2, vec![], "revoke").unwrap());
    changes.recv_timeout(Duration::from_millis(500)).unwrap();
    release.send(()).unwrap();
    assert!(result.join().unwrap().is_err());
    revoke.join().unwrap();
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM mem_proposals", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    assert!(
        !db.pending_outbox("consumer", 100)
            .unwrap()
            .iter()
            .any(|e| e.topic == "memory.proposed")
    );
}

#[test]
fn corrupted_or_rolled_back_intent_ledger_fails_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let (db, service) = open(&path);
    let journal = path.with_extension("policy.mwd");
    let old = std::fs::read(&journal).unwrap();
    service.replace_grants(1, vec![grant()], "grant").unwrap();
    drop(service);
    drop(db);
    std::fs::write(&journal, &old).unwrap();
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_policy::migration()).unwrap();
    registry
        .register(memoweave_policy::journal_migration())
        .unwrap();
    registry
        .register(Migration {
            owner: "MEM",
            version: 1,
            tables: &["mem_proposals"],
            sql: "CREATE TABLE mem_proposals(id TEXT PRIMARY KEY,body TEXT NOT NULL);",
        })
        .unwrap();
    let db = Storage::open(&path, DatabaseKey::from_bytes([5; 32]), &registry).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(77), [5; 32]);
    assert!(
        PolicyService::open(
            db.module_writer("POL").unwrap(),
            db.read_view(),
            key.protected_document(journal.clone(), "POL-intents")
                .unwrap()
        )
        .is_err()
    );
    let mut corrupted = old;
    let last = corrupted.len() - 1;
    corrupted[last] ^= 1;
    std::fs::write(&journal, corrupted).unwrap();
    assert!(
        PolicyService::open(
            db.module_writer("POL").unwrap(),
            db.read_view(),
            key.protected_document(journal, "POL-intents").unwrap()
        )
        .is_err()
    );
}
