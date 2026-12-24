use memoweave_domain::Epochs;
use memoweave_retrieval::*;
use memoweave_storage::*;

fn registry(upgraded: bool) -> MigrationRegistry {
    let mut registry = MigrationRegistry::default();
    for migration in [
        migration(),
        index_generation::semantic_migration(),
        lifecycle::lifecycle_migration(),
    ] {
        registry.register(migration).unwrap();
    }
    if upgraded {
        registry.register(exact_term_document_migration()).unwrap();
    }
    registry
}

#[test]
fn existing_sqlcipher_profile_upgrades_without_rebuilding_terms_and_uses_document_index() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("main.db");
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([45; 16]), [46; 32]);
    {
        let db = Storage::open(&path, key.database_key().unwrap(), &registry(false)).unwrap();
        let spec = CommandSpec {
            idempotency_key: "ret:migration:fixture".into(),
            input_hash: "a".repeat(64),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            compare_and_swap: vec![],
        };
        db.module_writer("RET")
            .unwrap()
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "INSERT INTO ret_exact_terms VALUES('retained-document','保',0,1,'short')",
                        [],
                    )?;
                    Ok(serde_json::json!({"inserted":true}))
                },
            )
            .unwrap();
    }
    for _ in 0..2 {
        let db = Storage::open(&path, key.database_key().unwrap(), &registry(true)).unwrap();
        let terms = db
            .read_view()
            .query(|c| {
                c.query_map(
                    "SELECT term FROM ret_exact_terms WHERE document_key=?1",
                    ["retained-document"],
                    |r| r.get::<_, String>(0),
                )
            })
            .unwrap();
        assert_eq!(terms, vec!["保"]);
        let plan = db
            .read_view()
            .query(|c| {
                c.query_map(
                    "EXPLAIN QUERY PLAN SELECT rowid FROM ret_exact_terms WHERE document_key=?1",
                    ["retained-document"],
                    |r| r.get::<_, String>(3),
                )
            })
            .unwrap();
        assert!(
            plan.iter()
                .any(|line| line.contains("SEARCH") && line.contains("ret_terms_document")),
            "{plan:?}"
        );
        assert_eq!(db.memory_seq().unwrap(), 1);
    }
}
