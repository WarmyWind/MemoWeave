use memoweave_storage::*;

fn registry() -> MigrationRegistry {
    let mut r = MigrationRegistry::default();
    r.register(Migration {owner:"MEM",version:1,tables:&["mem_facts"],sql:"CREATE TABLE mem_facts(id TEXT PRIMARY KEY,body TEXT NOT NULL); INSERT INTO mem_facts VALUES('one','confidential migration fixture');"}).unwrap();
    r.register(Migration {
        owner: "POL",
        version: 1,
        tables: &["pol_grants"],
        sql: "CREATE TABLE pol_grants(id TEXT PRIMARY KEY);",
    })
    .unwrap();
    r
}

#[test]
fn duplicate_versions_and_cross_module_ownership_fail_before_open() {
    let mut r = registry();
    assert!(
        r.register(Migration {
            owner: "MEM",
            version: 1,
            tables: &[],
            sql: "SELECT 1"
        })
        .is_err()
    );
    assert!(
        r.register(Migration {
            owner: "POL",
            version: 2,
            tables: &["mem_facts"],
            sql: "SELECT 1"
        })
        .is_err()
    );
}

#[test]
fn real_sqlcipher_requires_the_correct_key_and_preserves_migrations() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    let db = Storage::open(&path, DatabaseKey::from_bytes([7; 32]), &registry()).unwrap();
    let text = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT body FROM mem_facts WHERE id='one'", [], |r| {
                r.get::<_, String>(0)
            })
        })
        .unwrap();
    assert_eq!(text, "confidential migration fixture");
    assert!(!db.cipher_version().unwrap().is_empty());
    println!(
        "{}",
        serde_json::json!({"probe":"real_sqlcipher","cipher_version":db.cipher_version().unwrap(),"compile_options":db.features().unwrap()})
    );
    assert!(
        db.features()
            .unwrap()
            .iter()
            .any(|s| s.contains("ENABLE_FTS5"))
    );
    assert!(
        db.read_view()
            .query(|c| c.query_row("DELETE FROM mem_facts", [], |_| Ok(())))
            .is_err()
    );
    assert!(
        db.read_view()
            .query(|c| c.query_row("ATTACH ':memory:' AS other", [], |_| Ok(())))
            .is_err()
    );
    assert!(
        db.read_view()
            .query(|c| c.query_row("PRAGMA query_only=OFF", [], |_| Ok(())))
            .is_err()
    );
    drop(db);
    let bytes = std::fs::read(&path).unwrap();
    assert_ne!(&bytes[..16], b"SQLite format 3\0");
    assert!(!bytes.windows(12).any(|w| w == b"confidential"));
    assert!(Storage::open(&path, DatabaseKey::from_bytes([8; 32]), &registry()).is_err());
    let plain = rusqlite::Connection::open(&path).unwrap();
    assert!(
        plain
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                .get::<_, i64>(0))
            .is_err()
    );
    drop(plain);
    let db = Storage::open(&path, DatabaseKey::from_bytes([7; 32]), &registry()).unwrap();
    assert_eq!(
        db.read_view()
            .query(|c| c.query_row("SELECT count(*) FROM mem_facts", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        1
    );
}

#[test]
fn editing_an_applied_migration_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("main.db");
    drop(Storage::open(&path, DatabaseKey::from_bytes([1; 32]), &registry()).unwrap());
    let mut changed = MigrationRegistry::default();
    changed
        .register(Migration {
            owner: "MEM",
            version: 1,
            tables: &["mem_facts"],
            sql: "DROP TABLE mem_facts;",
        })
        .unwrap();
    assert!(Storage::open(&path, DatabaseKey::from_bytes([1; 32]), &changed).is_err());
}
