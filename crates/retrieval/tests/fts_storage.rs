use memoweave_domain::Epochs;
use memoweave_storage::*;

#[test]
fn actual_sqlcipher_fts5_can_write_query_delete_and_keep_module_ownership() {
    let temp = tempfile::tempdir().unwrap();
    let mut migrations = MigrationRegistry::default();
    migrations.register(Migration{owner:"RET",version:1,tables:&["ret_documents","ret_fulltext"],sql:"CREATE TABLE ret_documents(rowid INTEGER PRIMARY KEY,doc_key TEXT NOT NULL UNIQUE); CREATE VIRTUAL TABLE ret_fulltext USING fts5(tokens,content='',contentless_delete=1);"}).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([91; 16]), [92; 32]);
    let db = Storage::open(
        temp.path().join("main.db"),
        key.database_key().unwrap(),
        &migrations,
    )
    .unwrap();
    let writer = db.module_writer("RET").unwrap();
    let spec = CommandSpec {
        idempotency_key: "fts:test:insert".into(),
        input_hash: "a".repeat(64),
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        compare_and_swap: vec![],
    };
    writer
        .command(
            &spec,
            || Ok(()),
            |tx| {
                tx.execute(
                    "INSERT INTO ret_documents VALUES(1,'controlled-public-fixture')",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO ret_fulltext(rowid,tokens) VALUES(1,?1)",
                    ["hello t111222"],
                )?;
                Ok(serde_json::json!({"rowid":1}))
            },
        )
        .unwrap();
    let rows = db
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT rowid FROM ret_fulltext WHERE ret_fulltext MATCH ?1",
                ["\"hello\""],
                |r| r.get::<_, i64>(0),
            )
        })
        .unwrap();
    assert_eq!(rows, vec![1]);
    let deletion = CommandSpec {
        idempotency_key: "fts:test:delete".into(),
        input_hash: "b".repeat(64),
        ..spec
    };
    writer
        .command(
            &deletion,
            || Ok(()),
            |tx| {
                tx.execute("DELETE FROM ret_fulltext WHERE rowid=1", [])?;
                tx.execute("DELETE FROM ret_documents WHERE rowid=1", [])?;
                Ok(serde_json::json!({"removed":1}))
            },
        )
        .unwrap();
    assert!(
        db.read_view()
            .query(|c| c.query_map(
                "SELECT rowid FROM ret_fulltext WHERE ret_fulltext MATCH ?1",
                ["\"hello\""],
                |r| r.get::<_, i64>(0)
            ))
            .unwrap()
            .is_empty()
    );
}
