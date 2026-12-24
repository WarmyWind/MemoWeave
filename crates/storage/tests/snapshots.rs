use memoweave_domain::{DeviceId, Epochs, SourceRef, StreamId};
use memoweave_storage::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

fn registry(version: u32, broken: bool) -> MigrationRegistry {
    let mut r = MigrationRegistry::default();
    r.register(Migration {owner:"MEM",version:1,tables:&["mem_events","mem_evidence"],sql:"CREATE TABLE mem_events(id INTEGER PRIMARY KEY,day INTEGER NOT NULL,body TEXT NOT NULL,hash TEXT NOT NULL); CREATE TABLE mem_evidence(id INTEGER PRIMARY KEY,event_id INTEGER NOT NULL REFERENCES mem_events(id),source_hash TEXT NOT NULL);"}).unwrap();
    if version >= 2 {
        r.register(Migration {owner:"MEM",version:2,tables:&["mem_events","mem_evidence","mem_generation"],sql:"ALTER TABLE mem_events ADD COLUMN timezone TEXT NOT NULL DEFAULT 'Asia/Shanghai'; CREATE TABLE mem_generation(singleton INTEGER PRIMARY KEY CHECK(singleton=1),value INTEGER NOT NULL); INSERT INTO mem_generation VALUES(1,1); CREATE INDEX mem_evidence_event ON mem_evidence(event_id);"}).unwrap();
    }
    if version >= 3 {
        r.register(Migration {owner:"MEM",version:3,tables:&["mem_events","mem_evidence","mem_generation"],sql:if broken {"ALTER TABLE mem_events ADD COLUMN known_at INTEGER; UPDATE mem_generation SET value=9; THIS IS A DELIBERATE MIGRATION FAILURE;"} else {"ALTER TABLE mem_events ADD COLUMN known_at INTEGER NOT NULL DEFAULT 20261114; UPDATE mem_generation SET value=2; CREATE INDEX mem_events_day ON mem_events(day,id);"}}).unwrap();
    }
    r
}
fn key() -> DatabaseKey {
    DatabaseKey::from_bytes([119; 32])
}
fn spec(index: u32) -> CommandSpec {
    CommandSpec {
        idempotency_key: format!("snapshot-test-{index}"),
        input_hash: format!("{:x}", Sha256::digest(index.to_le_bytes())),
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        compare_and_swap: vec![],
    }
}
fn fill(db: &Storage, start: u32, days: u32, per_day: u32) {
    let writer = db.module_writer("MEM").unwrap();
    for day in start..start + days {
        writer.command(&spec(day),||Ok(()),|tx|{
            for item in 0..per_day {
                let id=day*per_day+item;let text=format!("明确编写的180日存储迁移样本 day={day} id={id}：事件发生时间、证据引用、时区和原文hash均需守恒。{}","本样本不作为自然工作理解质量真值。".repeat(8));
                let hash=format!("{:x}",Sha256::digest(text.as_bytes()));
                tx.execute("INSERT INTO mem_events(id,day,body,hash) VALUES(?1,?2,?3,?4)",rusqlite::params![id,day,text,hash])?;
                for n in 0..2 {tx.execute("INSERT INTO mem_evidence(id,event_id,source_hash) VALUES(?1,?2,?3)",rusqlite::params![id*2+n,id,hash])?;}
            }
            Ok(json!({"day":day}))
        }).unwrap();
    }
}
fn tally(db: &Storage) -> (u64, u64, String) {
    let rows = db
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT id,day,body,hash FROM mem_events ORDER BY id",
                [],
                |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
        })
        .unwrap();
    let mut hasher = Sha256::new();
    for (id, day, body, hash) in &rows {
        assert_eq!(*hash, format!("{:x}", Sha256::digest(body.as_bytes())));
        hasher.update(id.to_le_bytes());
        hasher.update(day.to_le_bytes());
        hasher.update(hash.as_bytes());
    }
    let evidence = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM mem_evidence", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    let bad=db.read_view().query(|c|c.query_row("SELECT count(*) FROM mem_evidence e LEFT JOIN mem_events w ON e.event_id=w.id WHERE w.id IS NULL OR e.source_hash<>w.hash",[],|r|r.get::<_,i64>(0))).unwrap();
    assert_eq!(bad, 0);
    (
        rows.len() as u64,
        evidence.try_into().unwrap(),
        format!("{:x}", hasher.finalize()),
    )
}

#[test]
fn three_cipher_schema_versions_preserve_180_days_and_failed_upgrade_rolls_back() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("migration.db");
    let began = Instant::now();
    let first = Storage::open(&path, key(), &registry(1, false)).unwrap();
    fill(&first, 0, 180, 30);
    let before = tally(&first);
    assert_eq!((before.0, before.1), (5400, 10800));
    drop(first);
    let second = Storage::open(&path, key(), &registry(2, false)).unwrap();
    assert_eq!(before, tally(&second));
    drop(second);
    assert!(Storage::open(&path, key(), &registry(3, true)).is_err());
    let rolled = Storage::open(&path, key(), &registry(2, false)).unwrap();
    assert_eq!(before, tally(&rolled));
    assert_eq!(
        rolled
            .read_view()
            .query(|c| c.query_row(
                "SELECT value FROM mem_generation WHERE singleton=1",
                [],
                |r| r.get::<_, u32>(0)
            ))
            .unwrap(),
        1
    );
    drop(rolled);
    let third = Storage::open(&path, key(), &registry(3, false)).unwrap();
    assert_eq!(before, tally(&third));
    assert_eq!(
        third
            .read_view()
            .query(|c| c.query_row(
                "SELECT value FROM mem_generation WHERE singleton=1",
                [],
                |r| r.get::<_, u32>(0)
            ))
            .unwrap(),
        2
    );
    drop(third);
    assert!(Storage::open(&path, key(), &registry(2, false)).is_err());
    println!(
        "STO_MIGRATION schema_versions=3 days=180 events=5400 evidence=10800 foreign_key_or_hash_errors=0 failed_upgrade_rolled_back=true downgrade_refused=true elapsed_ms={}",
        began.elapsed().as_millis()
    );
}

#[test]
fn a_late_migration_failure_keeps_the_entire_previous_schema_readable() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("migration.db");
    let first = Storage::open(&path, key(), &registry(1, false)).unwrap();
    fill(&first, 0, 3, 2);
    let baseline = tally(&first);
    let original_sequence = first.memory_seq().unwrap();
    let original_catalog = first.migration_catalog().unwrap();
    drop(first);
    let original_bytes = std::fs::read(&path).unwrap();

    let failed = Storage::open(&path, key(), &registry(3, true));
    assert!(matches!(failed, Err(StorageError::Sqlite(_))));
    let ciphertext_unchanged = std::fs::read(&path).unwrap() == original_bytes;
    let reopened = Storage::open(&path, key(), &registry(1, false));
    println!(
        "STO_MIGRATION_BATCH versions_attempted=2 previous_schema_reopened={} ciphertext_unchanged={ciphertext_unchanged}",
        reopened.is_ok()
    );
    let reopened = reopened.unwrap();
    assert_eq!(reopened.migration_catalog().unwrap(), original_catalog);
    assert_eq!(reopened.memory_seq().unwrap(), original_sequence);
    assert_eq!(tally(&reopened), baseline);
    drop(reopened);

    let retried = Storage::open(&path, key(), &registry(3, false)).unwrap();
    assert_eq!(tally(&retried), baseline);
    assert_eq!(
        retried.migration_catalog().unwrap().len(),
        original_catalog.len() + 2
    );
    drop(retried);
    assert!(matches!(
        Storage::open(&path, key(), &registry(1, false)),
        Err(StorageError::UnavailableMigration)
    ));
    println!(
        "STO_MIGRATION_RETRY events=6 evidence=12 successful_migrations=2 downgrade_refused=true"
    );
}

#[test]
fn actual_wal_snapshot_stays_encrypted_and_has_one_exact_commit_during_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let snapshots = tmp.path().join("snapshots");
    std::fs::create_dir(&snapshots).unwrap();
    let db = Arc::new(Storage::open(&path, key(), &registry(3, false)).unwrap());
    fill(&db, 0, 20, 100);
    let active = Arc::new(AtomicBool::new(false));
    let writer = db.clone();
    let flag = active.clone();
    let background = std::thread::spawn(move || {
        flag.store(true, Ordering::Release);
        fill(&writer, 20, 80, 100)
    });
    while !active.load(Ordering::Acquire) {
        std::thread::yield_now()
    }
    let mut times = Vec::new();
    let mut receipts = Vec::new();
    for _ in 0..3 {
        let receipt = db.create_snapshot(&snapshots, || Ok(())).unwrap();
        db.verify_snapshot(&receipt).unwrap();
        let restore = tmp
            .path()
            .join(format!("isolated-restore-{}.db", receipt.id));
        std::fs::copy(&receipt.path, &restore).unwrap();
        let snapshot = Storage::open(&restore, key(), &registry(3, false)).unwrap();
        let counts = tally(&snapshot);
        assert_eq!(snapshot.memory_seq().unwrap(), receipt.memory_seq);
        assert_eq!(counts.0, receipt.memory_seq * 100);
        assert_eq!(counts.1, counts.0 * 2);
        let bytes = std::fs::read(&receipt.path).unwrap();
        assert_ne!(&bytes[..16], b"SQLite format 3\0");
        assert!(!bytes.windows(15).any(|w| w == b"snapshot-test-0"));
        times.push(receipt.elapsed_ms);
        receipts.push(receipt);
    }
    background.join().unwrap();
    assert_eq!(db.memory_seq().unwrap(), 100);
    assert_eq!(tally(&db).0, 10000);
    // A read-only verification may create SQLite sidecars, but does not change
    // the hash of the published ciphertext main file.
    for receipt in &receipts {
        db.verify_snapshot(receipt).unwrap();
    }
    let denied = db.create_snapshot(&snapshots, || {
        Err(StorageError::Rejected("test_revoked".into()))
    });
    assert!(denied.is_err());
    assert_eq!(
        std::fs::read_dir(&snapshots)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|p| p.path().extension().is_some_and(|e| e == "partial"))
            .count(),
        0
    );
    println!(
        "STO_SNAPSHOT actual_sqlcipher=true concurrent_write_days=80 snapshots=3 memory_seq={:?} elapsed_ms={times:?} half_transactions=0 plaintext_databases=0",
        receipts.iter().map(|r| r.memory_seq).collect::<Vec<_>>()
    );
}

#[test]
fn actual_missing_blob_and_unwritable_blob_namespace_never_return_false_bytes_or_receipts() {
    let tmp = tempfile::tempdir().unwrap();
    let profile = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [120; 32]);
    let root = tmp.path().join("blobs");
    let store = BlobStore::new(&root, &profile).unwrap();
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let first = store
        .put(
            source.clone(),
            epochs.clone(),
            "test",
            b"existing valid ciphertext",
        )
        .unwrap();
    let missing = store
        .put(
            source.clone(),
            epochs.clone(),
            "test",
            b"identified missing ciphertext",
        )
        .unwrap();
    std::fs::remove_file(root.join(&missing.relative_path)).unwrap();
    assert!(
        matches!(store.get(&missing),Err(StorageError::Io(e)) if e.kind()==std::io::ErrorKind::NotFound)
    );
    assert_eq!(store.get(&first).unwrap(), b"existing valid ciphertext");
    let blocked = tmp.path().join("blocked");
    std::fs::create_dir(&blocked).unwrap();
    for prefix in 0..256 {
        std::fs::write(
            blocked.join(format!("{prefix:02x}")),
            b"deliberate isolated namespace obstruction",
        )
        .unwrap();
    }
    let store = BlobStore::new(blocked, &profile).unwrap();
    assert!(
        store
            .put(source, epochs, "test", b"must not acknowledge this write")
            .is_err()
    );
    println!(
        "STO_BLOB actual_missing_file=true existing_valid_read=true actual_io_failure=true false_receipts=0 host_disk_modified=false"
    );
}

#[test]
fn snapshot_mid_copy_revocation_and_tampered_metadata_never_become_valid_receipts() {
    use std::sync::atomic::AtomicU32;
    let tmp = tempfile::tempdir().unwrap();
    let directory = tmp.path().join("snapshots");
    std::fs::create_dir(&directory).unwrap();
    let db = Storage::open(tmp.path().join("main.db"), key(), &registry(3, false)).unwrap();
    fill(&db, 0, 5, 100);
    let calls = AtomicU32::new(0);
    let result = db.create_snapshot(&directory, || {
        if calls.fetch_add(1, Ordering::SeqCst) >= 2 {
            Err(StorageError::Rejected("test_revoked_mid_copy".into()))
        } else {
            Ok(())
        }
    });
    assert!(result.is_err());
    assert!(calls.load(Ordering::SeqCst) >= 3);
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
    let receipt = db.create_snapshot(&directory, || Ok(())).unwrap();
    db.verify_snapshot(&receipt).unwrap();
    let mut bad = receipt.clone();
    bad.memory_seq += 1;
    assert!(db.verify_snapshot(&bad).is_err());
    bad = receipt.clone();
    bad.migrations.pop();
    assert!(db.verify_snapshot(&bad).is_err());
    let another = Storage::open(
        tmp.path().join("other.db"),
        DatabaseKey::from_bytes([121; 32]),
        &registry(3, false),
    )
    .unwrap();
    assert!(another.verify_snapshot(&receipt).is_err());
    let mut bytes = std::fs::read(&receipt.path).unwrap();
    let n = bytes.len();
    bytes[n - 1] ^= 1;
    std::fs::write(&receipt.path, &bytes).unwrap();
    assert!(db.verify_snapshot(&receipt).is_err());
    bad = receipt;
    bad.encrypted_sha256 = format!("{:x}", Sha256::digest(&bytes));
    assert!(db.verify_snapshot(&bad).is_err());
    println!(
        "STO_SNAPSHOT_NEGATIVE mid_copy_revocation=true leftover_files=0 altered_commit_rejected=true altered_migrations_rejected=true wrong_key_rejected=true tamper_even_with_rehashed_receipt_rejected=true"
    );
}

#[cfg(feature = "fault-injection")]
#[test]
fn actual_sqlite_full_rolls_back_command_and_reopens_previous_data() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("full.db");
    let db = Storage::open(&path, key(), &registry(1, false)).unwrap();
    fill(&db, 0, 1, 2);
    let before = tally(&db);
    let seq = db.memory_seq().unwrap();
    db.set_test_page_limit(None).unwrap();
    let result = db.module_writer("MEM").unwrap().command(
        &spec(999),
        || Ok(()),
        |tx| {
            tx.execute(
                "INSERT INTO mem_events(id,day,body,hash) VALUES(999,999,?1,'deliberately_fails')",
                ["f".repeat(2 * 1024 * 1024)],
            )?;
            Ok(json!({"saved":true}))
        },
    );
    assert!(
        matches!(result,Err(StorageError::Sqlite(rusqlite::Error::SqliteFailure(e,_))) if e.code==rusqlite::ErrorCode::DiskFull)
    );
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert_eq!(tally(&db), before);
    drop(db);
    let reopened = Storage::open(&path, key(), &registry(1, false)).unwrap();
    assert_eq!(tally(&reopened), before);
    assert_eq!(reopened.memory_seq().unwrap(), seq);
    println!(
        "STO_FULL actual_sqlite_full=true allocation_ceiling_not_host_volume_full=true false_receipts=0 rollback_preserved=true reopened=true"
    );
}
