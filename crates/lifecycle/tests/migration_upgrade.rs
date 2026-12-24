//! Real SQLCipher upgrade from the accepted portable schema. The sentinel is
//! deliberately authored bytes, not a claim about natural business imports.
use memoweave_domain::*;
use memoweave_lifecycle::{retention::*, temporary_scope::*, *};
use memoweave_storage::{CommandSpec, DatabaseKey, MigrationRegistry, Storage};
use serde_json::json;
use std::sync::Arc;

fn open(
    path: &std::path::Path,
    migrations: &[memoweave_storage::Migration],
) -> memoweave_storage::Result<Storage> {
    let mut registry = MigrationRegistry::default();
    for migration in migrations {
        registry.register(migration.clone())?;
    }
    Storage::open(
        path.join("main.db"),
        DatabaseKey::from_bytes([139; 32]),
        &registry,
    )
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}

#[test]
fn schedule_index_adopts_existing_due_registrations_and_partial_receipts() {
    use TextCleanupOwner::{Ingestion, IngestionDependencies, Retrieval, RetrievalDependencies};
    let directory = tempfile::tempdir().unwrap();
    let chain = migrations();
    let legacy = open(directory.path(), &chain[..6]).unwrap();
    let store = |db: &Storage| {
        RetentionStore::new(
            db.module_writer("LIF").unwrap(),
            db.read_view(),
            Arc::new(|| 220 * DAY_MS),
            Arc::new(|| true),
        )
        .unwrap()
    };
    let retention = store(&legacy);
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let entry = |source: SourceRef, anchor_ms| RetentionRegistration {
        key: source_text_key(&source),
        owner: "ING".into(),
        class: RetentionClass::WorkText,
        anchor_ms,
        explicit_until_ms: None,
        sources: vec![source],
        derived_keys: vec![],
    };
    let due = retention
        .register(entry(source.clone(), DAY_MS), epochs())
        .unwrap();
    retention
        .register(
            entry(
                SourceRef {
                    sequence: 2,
                    ..source
                },
                220 * DAY_MS,
            ),
            epochs(),
        )
        .unwrap();
    let source_steps = [
        Ingestion,
        IngestionDependencies,
        Retrieval,
        RetrievalDependencies,
    ];
    for owner in source_steps {
        retention
            .record_text_cleanup(owner, std::slice::from_ref(&due), epochs(), &|| true)
            .unwrap();
    }
    drop(retention);
    drop(legacy);
    let upgraded = open(directory.path(), &chain).unwrap();
    let retention = store(&upgraded);
    assert!(
        retention
            .pending_text_cleanup_page_for(None, 32, &source_steps)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        retention.pending_text_cleanup_page(None, 32).unwrap(),
        [due]
    );
}

#[test]
fn legacy_retention_operations_remain_readable_with_unknown_phone_scope() {
    let dir = tempfile::tempdir().unwrap();
    let chain = migrations();
    let legacy = open(dir.path(), &chain[..7]).unwrap();
    let operation = RunId::new();
    legacy.module_writer("LIF").unwrap().command(&CommandSpec {
        idempotency_key: "legacy-retention-operation".into(),
        input_hash: "8".repeat(64),
        epochs: epochs(),
        compare_and_swap: vec![],
    }, || Ok(()), |tx| {
        tx.execute(
            "INSERT INTO lif_retention_operations VALUES(?1,2,30,'[]','[]')",
            rusqlite::params![operation.to_string()],
        )?;
        Ok(json!(true))
    }).unwrap();
    drop(legacy);

    let upgraded = open(dir.path(), &chain).unwrap();
    let store = RetentionStore::new(
        upgraded.module_writer("LIF").unwrap(),
        upgraded.read_view(),
        Arc::new(|| DAY_MS),
        Arc::new(|| true),
    ).unwrap();
    let status = store.retention_operation(operation).unwrap().unwrap();
    assert_eq!(status.work_days, 30);
    assert_eq!(status.policy_revision, 2);
    assert!(status.phone_devices.is_none());
}

#[test]
fn accepted_portable_v2_upgrades_through_retention_v8_without_changing_import_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let old = open(dir.path(), &[migration(), portable_migration()]).unwrap();
    let operation = RunId::new();
    let revision = RevisionId::new();
    let body = "Public authored migration sentinel, not an imported work record.";
    let spec = CommandSpec {
        idempotency_key: "migration-sentinel".into(),
        input_hash: "9".repeat(64),
        epochs: epochs(),
        compare_and_swap: vec![],
    };
    old.module_writer("LIF")
        .unwrap()
        .command(
            &spec,
            || Ok(()),
            |tx| {
                tx.execute(
                    "INSERT INTO lif_imported_objects VALUES(?1,?2,'MEM',?3,1,?4,?5)",
                    rusqlite::params![
                        operation.to_string(),
                        revision.to_string(),
                        EntityId::new().to_string(),
                        "9".repeat(64),
                        body
                    ],
                )?;
                tx.execute(
                    "INSERT INTO lif_imported_originals VALUES(?1,?2,?3,?4)",
                    rusqlite::params![
                        operation.to_string(),
                        revision.to_string(),
                        "9".repeat(64),
                        body.as_bytes()
                    ],
                )?;
                Ok(json!(true))
            },
        )
        .unwrap();
    drop(old);
    let upgraded = open(dir.path(), &migrations()).unwrap();
    let objects = upgraded
        .read_view()
        .query(|c| {
            c.query_row("SELECT body_json FROM lif_imported_objects", [], |r| {
                r.get::<_, String>(0)
            })
        })
        .unwrap();
    let original = upgraded
        .read_view()
        .query(|c| {
            c.query_row("SELECT body FROM lif_imported_originals", [], |r| {
                r.get::<_, Vec<u8>>(0)
            })
        })
        .unwrap();
    assert_eq!(objects, body);
    assert_eq!(original, body.as_bytes());
    let versions = upgraded
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT version FROM sto_migrations WHERE owner='LIF' ORDER BY version",
                [],
                |r| r.get::<_, u32>(0),
            )
        })
        .unwrap();
    assert_eq!(versions, vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
    let retention = RetentionStore::new(
        upgraded.module_writer("LIF").unwrap(),
        upgraded.read_view(),
        Arc::new(|| 1_000_000),
        Arc::new(|| true),
    )
    .unwrap();
    let temporary = TemporaryScopeRegistry::new(
        upgraded.module_writer("LIF").unwrap(),
        upgraded.read_view(),
        BootId::new(),
        epochs(),
        Arc::new(|| 1_000_000),
        vec![],
    )
    .unwrap();
    assert!(!retention.allows("unregistered"));
    assert!(
        retention
            .recent_retention_operations(10)
            .unwrap()
            .is_empty()
    );
    assert!(
        retention
            .pending_text_cleanup_page(None, 32)
            .unwrap()
            .is_empty()
    );
    assert!(temporary.pending_cleanup().unwrap().is_empty());
    drop(temporary);
    drop(retention);
    drop(upgraded);
    assert_eq!(
        open(dir.path(), &migrations())
            .unwrap()
            .read_view()
            .query(
                |c| c.query_row("SELECT body_json FROM lif_imported_objects", [], |r| r
                    .get::<_, String>(
                    0
                ))
            )
            .unwrap(),
        body
    );
    println!(
        "LIF_SCHEMA accepted_portable_v2_preserved=true retention_v3=true temporary_v4=true text_receipts_v5=true sqlcipher_close_reopen=true old_import_bytes_unchanged=true"
    );
}
#[test]
fn unreleased_conflicting_prototype_schema_fails_closed_instead_of_reinterpreting_version_two() {
    let dir = tempfile::tempdir().unwrap();
    let mut retention = retention_migration();
    retention.version = 2;
    let mut temporary = temporary_scope_migration();
    temporary.version = 3;
    let prototype = [migration(), retention, temporary];
    drop(open(dir.path(), &prototype).unwrap());
    assert!(matches!(
        open(dir.path(), &migrations()),
        Err(memoweave_storage::StorageError::Migration(_))
    ));
    let old = open(dir.path(), &prototype).unwrap();
    assert_eq!(
        old.read_view()
            .query(|c| c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='lif_temporary_runs'",
                [],
                |r| r.get::<_, i64>(0)
            ))
            .unwrap(),
        1
    );
    println!(
        "LIF_SCHEMA conflicting_unreleased_prototype_rejected=true no_silent_version_rewrite=true previous_schema_still_readable=true"
    );
}
