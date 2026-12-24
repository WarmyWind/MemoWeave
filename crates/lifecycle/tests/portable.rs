//! Real ING/MEM/SQLCipher transfer; explicitly authored task/report DTOs test
//! graph conservation, not natural-work extraction or operational restoration.
#[path = "../../memory/tests/common/mod.rs"]
mod fixture;
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::*;
use memoweave_lifecycle::restore::{stage_authenticated_backup, stage_backup_with_deletion_replay};
use memoweave_lifecycle::retention::{
    DAY_MS, RetentionClass, RetentionRegistration, RetentionStore, source_binary_key,
    source_text_key,
};
use memoweave_lifecycle::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
};

struct SnapshotPort {
    module: &'static str,
    objects: Vec<PortableObject>,
}
impl LifecycleParticipant for SnapshotPort {
    fn module_id(&self) -> &'static str {
        self.module
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        LifecycleCapabilities {
            export: true,
            ..Default::default()
        }
    }
    fn apply(&self, _: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        panic!("read-only DTO snapshot must never grant lifecycle writes")
    }
    fn export(
        &self,
        _: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        assert!(after.is_none());
        assert!(limit >= self.objects.len() as u32);
        Ok(PortablePage {
            objects: self.objects.clone(),
            next: None,
        })
    }
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 7,
    }
}
fn revision(id: EntityId) -> RevisionRef {
    RevisionRef {
        entity_id: id,
        revision_id: RevisionId::new(),
        number: 1,
    }
}
struct Fixture {
    temp: tempfile::TempDir,
    plan: ExportPlan,
    allowed: Arc<AtomicBool>,
    source: Arc<SourceStore>,
    first: EvidenceRef,
}
fn plan() -> Fixture {
    plan_with_related_report(false)
}

fn plan_with_related_report(related_report_only: bool) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources, memory) = fixture::setup(temp.path(), allowed.clone());
    let person = memory
        .create_entity(
            Entity {
                id: EntityId::new(),
                kind: EntityKind::Person,
                name: "迁移用虚构人物甲".into(),
                scope_project: None,
                aliases: vec!["虚构甲".into()],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let text = "明确编写的迁移样本：截止日期2026-11-20。不是自然工作观察。";
    let first = fixture::source(&sources, text, 10, UseScope::LongTerm);
    let mut proposal = fixture::proposal(first.clone(), text, "2026-11-20", 10, UseScope::LongTerm);
    proposal.candidate.subject = Some(person.entity.id);
    let claim = memory.confirm_user(proposal, fixture::at(10)).unwrap();
    let term_text = "明确编写的术语说明：核版表示核对资料版本。";
    let term = fixture::source(&sources, term_text, 11, UseScope::LongTerm);
    let mut proposal = fixture::proposal(
        term.clone(),
        term_text,
        "核对资料版本",
        11,
        UseScope::LongTerm,
    );
    proposal.candidate.predicate = "terminology.definition".into();
    proposal.candidate.fields =
        BTreeMap::from([("meaning".into(), serde_json::json!("核对资料版本"))]);
    proposal.witnesses[0].field = "meaning".into();
    memory.confirm_user(proposal, fixture::at(11)).unwrap();
    let task_id = EntityId::new();
    let task = memoweave_tasks::Task {
        schema_version: 1,
        task_id,
        revision: revision(task_id),
        title: "迁移样本任务".into(),
        project: None,
        requester: Some(person.entity.id),
        assignee: None,
        explicit_assignment: true,
        acceptance: memoweave_tasks::Acceptance::Unknown,
        state: memoweave_tasks::TaskState::Pending,
        due_original: Some("2026-11-20".into()),
        due: memoweave_domain::calendar::CalendarResolution::Unknown {
            reason: "not part of this migration test".into(),
        },
        requirements: vec!["保持来源引用".into()],
        dependencies: vec![],
        completion_standard: memoweave_tasks::CompletionStandard::Unspecified,
        outcome_known: false,
        sources: vec![first.clone()],
        use_scope: UseScope::LongTerm,
    };
    let task_object = PortableObject {
        module_id: "TSK".into(),
        kind: PortableKind::Task,
        revision: task.revision.clone(),
        sources: vec![first.source.clone()],
        related_entities: vec![person.entity.id, claim.revision.entity_id],
        body: serde_json::to_value(task).unwrap(),
    };
    let report = memoweave_reporting::ReportAst {
        schema_version: 1,
        title: "迁移样本报告".into(),
        blocks: vec![memoweave_reporting::ReportBlock::Paragraph {
            text: "仅迁移任务及术语的引用，不声称已完成工作".into(),
            sources: vec!["S1".into()],
        }],
        source_index: vec![memoweave_reporting::SourceLabel {
            id: "S1".into(),
            label: "明确编写的迁移来源".into(),
        }],
    };
    report.validate().unwrap();
    let report_object = PortableObject {
        module_id: "RPT".into(),
        kind: PortableKind::Report,
        revision: revision(EntityId::new()),
        sources: if related_report_only {
            vec![term.source.clone()]
        } else {
            vec![first.source.clone(), term.source.clone()]
        },
        related_entities: vec![task_id, person.entity.id],
        body: serde_json::to_value(report).unwrap(),
    };
    let providers: Vec<Arc<dyn LifecycleParticipant>> = vec![
        sources.clone(),
        Arc::new(memory),
        Arc::new(SnapshotPort {
            module: "TSK",
            objects: vec![task_object],
        }),
        Arc::new(SnapshotPort {
            module: "RPT",
            objects: vec![report_object],
        }),
    ];
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Export,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: vec![first.source.clone(), term.source.clone()],
            purpose: "explicit portable fixture export".into(),
        },
        targets: vec![first.source.clone(), term.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let flag = allowed.clone();
    let mut plan = ExportPlan::collect(
        command,
        &providers,
        db.memory_seq().unwrap(),
        vec![],
        fixture::at(12),
        Arc::new(move |_| flag.load(Ordering::SeqCst)),
    )
    .unwrap();
    let bytes = sources
        .raw_bytes(&first.source, &UseScope::LongTerm)
        .unwrap();
    let mut forged = bytes.clone();
    forged[0] ^= 1;
    assert!(
        plan.add_original(OriginalInput {
            source: first.source.clone(),
            revision: first.source_revision.clone(),
            bytes: forged
        })
        .is_err()
    );
    plan.add_original(OriginalInput {
        source: first.source.clone(),
        revision: first.source_revision.clone(),
        bytes,
    })
    .unwrap();
    if related_report_only {
        plan.add_original(OriginalInput {
            source: term.source.clone(),
            revision: term.source_revision,
            bytes: sources.raw_bytes(&term.source, &UseScope::LongTerm).unwrap(),
        })
        .unwrap();
    }
    Fixture {
        temp,
        plan,
        allowed,
        source: sources,
        first,
    }
}
fn isolated(path: &Path) -> Storage {
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_lifecycle::migration()).unwrap();
    registry.register(portable_migration()).unwrap();
    Storage::open(path, DatabaseKey::from_bytes([213; 32]), &registry).unwrap()
}
#[test]
fn actual_ing_memory_and_typed_graph_preserve_ids_times_relations_and_original_hashes_in_isolated_db()
 {
    let f = plan();
    let before = f.plan.manifest().clone();
    let began = std::time::Instant::now();
    let result = f.plan.write(f.temp.path()).unwrap();
    assert!(result.complete);
    let db = isolated(&f.temp.path().join("isolated.db"));
    assert_eq!(
        import_isolated(&result.directory, &db).unwrap(),
        before.objects.len() as u64
    );
    let seq = db.memory_seq().unwrap();
    assert_eq!(
        import_isolated(&result.directory, &db).unwrap(),
        before.objects.len() as u64
    );
    assert_eq!(seq, db.memory_seq().unwrap());
    let imported = db
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT body_json,sha256 FROM lif_imported_objects ORDER BY revision_id",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
        })
        .unwrap();
    assert_eq!(imported.len(), before.objects.len());
    for (body, hash) in &imported {
        assert_eq!(sha256(body.as_bytes()), *hash);
        let object: PortableObject = serde_json::from_str(body).unwrap();
        let item = before
            .objects
            .iter()
            .find(|i| i.revision == object.revision)
            .unwrap();
        assert_eq!(item.sha256, *hash);
    }
    let objects = imported
        .iter()
        .map(|(body, _)| serde_json::from_str::<PortableObject>(body).unwrap())
        .collect::<Vec<_>>();
    assert!(objects.iter().any(|o| o.kind == PortableKind::Entity));
    assert!(objects.iter().any(|o| o.kind == PortableKind::Task));
    assert!(objects.iter().any(|o| o.kind == PortableKind::Report));
    assert!(
        objects
            .iter()
            .any(|o| o.body.to_string().contains("terminology.definition"))
    );
    assert!(
        objects
            .iter()
            .any(|o| o.body.to_string().contains("Asia/Shanghai"))
    );
    let original = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT sha256,body FROM lif_imported_originals", [], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
        })
        .unwrap();
    assert_eq!(original.0, before.originals[0].sha256);
    assert_eq!(sha256(&original.1), original.0);
    let all = objects
        .iter()
        .map(|o| o.revision.entity_id)
        .collect::<Vec<_>>();
    assert!(
        objects
            .iter()
            .all(|o| o.related_entities.iter().all(|id| all.contains(id)))
    );
    println!(
        "LIF_PORTABLE objects={} originals=1 duplicate_imports=0 hashes_preserved=true ids_relations_times=true elapsed_ms={}",
        objects.len(),
        began.elapsed().as_millis()
    );
}
#[test]
fn partial_path_failure_retries_only_failed_item_and_reports_exact_locations() {
    let f = plan();
    let directory = f.temp.path().join(f.plan.manifest().operation.to_string());
    std::fs::create_dir(&directory).unwrap();
    std::fs::create_dir(directory.join("objects")).unwrap();
    let obstruction = directory.join(&f.plan.manifest().objects[0].relative_path);
    std::fs::create_dir(&obstruction).unwrap();
    let first = f.plan.write(f.temp.path()).unwrap();
    assert!(!first.complete);
    assert!(first.manifest.is_none());
    assert_eq!(
        first
            .items
            .iter()
            .filter(|i| matches!(i.state, ExportItemState::Failed { .. }))
            .count(),
        1
    );
    std::fs::remove_dir(obstruction).unwrap();
    let second = f.plan.write(f.temp.path()).unwrap();
    assert!(second.complete);
    assert_eq!(
        second
            .items
            .iter()
            .filter(|i| matches!(i.state, ExportItemState::Written))
            .count(),
        1
    );
    assert_eq!(
        second
            .items
            .iter()
            .filter(|i| matches!(i.state, ExportItemState::VerifiedExisting))
            .count(),
        second.items.len() - 1
    );
    assert!(second.manifest.unwrap().is_file());
}
#[test]
fn backup_cross_profile_key_open_rejects_missing_wrong_tampered_and_exposes_no_plaintext_key() {
    let f = plan();
    let key = RecoveryKey::generate();
    let backup = f.plan.write_backup(f.temp.path(), &key, || true).unwrap();
    assert!(!backup.recovery_key_saved);
    assert!(!backup.production_restore_enabled);
    assert!(open_backup(&backup.directory, None).is_err());
    assert!(open_backup(&backup.directory, Some(&RecoveryKey::generate())).is_err());
    let elsewhere = RecoveryKey::from_bytes(*key.expose_for_separate_storage());
    let separate_key = f.temp.path().join("explicit-recovery-test.key");
    std::fs::write(&separate_key, key.expose_for_separate_storage()).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "recovery_probe_child",
            "--ignored",
            "--nocapture",
        ])
        .env("MEMOWEAVE_TEST_RECOVERY_BACKUP", &backup.directory)
        .env("MEMOWEAVE_TEST_RECOVERY_KEY", &separate_key)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(String::from_utf8_lossy(&child.stdout).contains(
        "LIF_RECOVERY_CHILD independent_process=true objects=9 profile_key_required=false"
    ));
    std::fs::remove_file(separate_key).unwrap();
    let recovered = open_backup(&backup.directory, Some(&elsewhere)).unwrap();
    assert_eq!(
        recovered.manifest().objects.len(),
        f.plan.manifest().objects.len()
    );
    for o in &f.plan.manifest().objects {
        assert_eq!(sha256(recovered.file(&o.relative_path).unwrap()), o.sha256)
    }
    for path in std::fs::read_dir(&backup.directory).unwrap() {
        let bytes = std::fs::read(path.unwrap().path()).unwrap();
        assert!(
            !bytes
                .windows(32)
                .any(|w| w == key.expose_for_separate_storage())
        );
        assert!(!String::from_utf8_lossy(&bytes).contains("迁移样本"));
        assert!(!String::from_utf8_lossy(&bytes).contains("deadline"));
    }
    let cipher = backup.directory.join("00000000.bin");
    let mut bytes = std::fs::read(&cipher).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&cipher, bytes).unwrap();
    assert!(open_backup(&backup.directory, Some(&key)).is_err());
    println!(
        "LIF_BACKUP portable_recovery_key=true missing_wrong_tamper_rejected=true profile_key_exported=false enabled_for_production=false"
    );
}
#[test]
fn portable_restore_rejects_a_database_with_operational_tables() {
    let fixture = plan();
    let export = fixture.plan.write(fixture.temp.path()).unwrap();
    let recovery = RecoveryKey::generate();
    let backup = fixture
        .plan
        .write_backup(fixture.temp.path(), &recovery, || true)
        .unwrap();
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    registry.register(memoweave_lifecycle::migration()).unwrap();
    registry.register(portable_migration()).unwrap();
    let operational = Storage::open(
        fixture.temp.path().join("operational.db"),
        DatabaseKey::from_bytes([157; 32]),
        &registry,
    )
    .unwrap();
    let before = operational.memory_seq().unwrap();
    let staged =
        stage_authenticated_backup(&backup.directory, Some(&recovery), &operational, || true);
    assert!(
        matches!(staged, Err(LifecycleError::NotAuthorized)),
        "operational target returned {staged:?}"
    );
    let imported = import_isolated(&export.directory, &operational);
    assert!(
        matches!(imported, Err(LifecycleError::NotAuthorized)),
        "operational target returned {imported:?}"
    );
    assert_eq!(operational.memory_seq().unwrap(), before);
    let after = operational
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT (SELECT count(*) FROM lif_imported_objects),
                        (SELECT count(*) FROM lif_imported_originals),
                        (SELECT count(*) FROM ing_sources)",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
        })
        .unwrap();
    assert_eq!(after, (0, 0, 0));
    println!(
        "LIF_QUARANTINE_TARGET operational_ing_tables=true backup_rejected=true portable_export_rejected=true writes=0"
    );
}

#[test]
fn managed_backup_keys_commit_separately_and_invalidation_survives_reopen() {
    use memoweave_lifecycle::managed_backup::ManagedBackups;
    let fixture = plan();
    let archived_at = fixture.plan.manifest().created_at.utc.timestamp_millis();
    let retention = managed_backup_fixture_retention(&fixture, archived_at + DAY_MS);
    let profile = memoweave_storage::ProfileKey::from_bytes(uuid::Uuid::new_v4(), [141; 32]);
    let archive_directory = fixture.temp.path().join("managed-archives");
    let index = fixture.temp.path().join("managed-keys.aead");
    let open = || {
        ManagedBackups::open(
            archive_directory.clone(),
            profile
                .protected_document(index.clone(), "test-managed-backups")
                .unwrap(),
            retention.0.clone(),
        )
        .unwrap()
    };
    let owned = open();
    let archive = owned.create(&fixture.plan, || true).unwrap();
    assert_eq!((archive.object_count, archive.original_count), (9, 1));
    assert!(!archive.key_invalidated);
    assert_eq!(
        owned.create(&fixture.plan, || true).unwrap().backup_id,
        archive.backup_id
    );
    assert_eq!(owned.list().unwrap().len(), 1);
    let ciphertext = archive_directory
        .join(format!("backup-{}", archive.backup_id))
        .join("envelope.json");
    let original_envelope = std::fs::read(&ciphertext).unwrap();
    let isolation = isolated(&fixture.temp.path().join("managed-quarantine.db"));
    let proof = owned.stage(archive.backup_id, &isolation, || true).unwrap();
    assert_eq!((proof.staged_objects, proof.staged_originals), (9, 1));
    let before = isolation.memory_seq().unwrap();
    drop(owned);
    let cold = open();
    assert_eq!(
        cold.stage(archive.backup_id, &isolation, || true).unwrap(),
        proof
    );
    assert_eq!(isolation.memory_seq().unwrap(), before);
    let held = index.with_extension("held-aead");
    std::fs::rename(&index, &held).unwrap();
    std::fs::create_dir(&index).unwrap();
    assert!(matches!(
        cold.invalidate(archive.backup_id),
        Err(LifecycleError::Persistence)
    ));
    assert!(!cold.list().unwrap()[0].key_invalidated);
    assert!(cold.list().unwrap()[0].invalidation_pending);
    assert!(matches!(
        cold.stage(archive.backup_id, &isolation, || true),
        Err(LifecycleError::NotAuthorized)
    ));
    std::fs::remove_dir(&index).unwrap();
    std::fs::rename(held, &index).unwrap();
    cold.invalidate(archive.backup_id).unwrap();
    drop(cold);
    let invalidated = open();
    assert!(invalidated.list().unwrap()[0].key_invalidated);
    assert!(
        invalidated
            .copies(LifecycleArtifacts::AllArtifacts)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        invalidated.stage(archive.backup_id, &isolation, || true),
        Err(LifecycleError::NotAuthorized)
    ));
    assert_eq!(isolation.memory_seq().unwrap(), before);
    assert_eq!(std::fs::read(&ciphertext).unwrap(), original_envelope);
    println!(
        "LIF_MANAGED_BACKUP authenticated_objects=9 originals=1 protected_key_reopen=true duplicate_archives=0 isolated_replay_writes=0 failed_catalog_commit_unconfirmed_and_denied=true invalidation_cold_reopen=true encrypted_envelope_byte_identical=true"
    );
}

fn managed_backup_fixture_retention(
    fixture: &Fixture,
    raw_expires: i64,
) -> (Arc<RetentionStore>, Arc<AtomicI64>) {
    let mut registry = MigrationRegistry::default();
    for step in memoweave_lifecycle::migrations() {
        registry.register(step).unwrap();
    }
    let storage = Storage::open(
        fixture.temp.path().join("archive-retention.db"),
        DatabaseKey::from_bytes([203; 32]),
        &registry,
    )
    .unwrap();
    let archived_at = fixture.plan.manifest().created_at.utc.timestamp_millis();
    let clock = Arc::new(AtomicI64::new(archived_at));
    let time = clock.clone();
    let retention = Arc::new(
        RetentionStore::new(
            storage.module_writer("LIF").unwrap(),
            storage.read_view(),
            Arc::new(move || time.load(Ordering::SeqCst)),
            Arc::new(|| true),
        )
        .unwrap(),
    );
    let source = &fixture.first.source;
    retention
        .register_batch(
            vec![
                RetentionRegistration {
                    key: source_text_key(source),
                    owner: "ING".into(),
                    class: RetentionClass::WorkText,
                    anchor_ms: archived_at,
                    explicit_until_ms: None,
                    sources: vec![source.clone()],
                    derived_keys: vec![],
                },
                RetentionRegistration {
                    key: source_binary_key(source),
                    owner: "ING".into(),
                    class: RetentionClass::FixedOriginal,
                    anchor_ms: archived_at,
                    explicit_until_ms: Some(raw_expires),
                    sources: vec![source.clone()],
                    derived_keys: vec![],
                },
            ],
            epochs(),
        )
        .unwrap();
    (retention, clock)
}

#[test]
fn archive_retention_expires_only_backups_with_the_expired_dimension() {
    use memoweave_lifecycle::managed_backup::ManagedBackups;
    let fixture = plan();
    let manifest = fixture.plan.manifest();
    let archived_at = manifest.created_at.utc.timestamp_millis();
    let raw_expires = archived_at + 1_000;
    let (retention, clock) = managed_backup_fixture_retention(&fixture, raw_expires);
    let source = fixture.first.source.clone();
    let text_plan = ExportPlan::collect(
        LifecycleCommand {
            operation_id: RunId::new(),
            action: LifecycleAction::Export,
            scope: AccessScope {
                grant_id: GrantId::new(),
                epochs: epochs(),
                allowed_sources: vec![source.clone()],
                purpose: "separate text fixture".into(),
            },
            targets: vec![source.clone()],
            artifacts: LifecycleArtifacts::AllArtifacts,
        },
        &[fixture.source.clone() as Arc<dyn LifecycleParticipant>],
        manifest.memory_seq,
        vec![],
        manifest.created_at.clone(),
        Arc::new(|_| true),
    )
    .unwrap();
    let root = fixture.temp.path();
    let index = root.join("keys.aead");
    let profile = memoweave_storage::ProfileKey::from_bytes(uuid::Uuid::new_v4(), [72; 32]);
    let open = || {
        ManagedBackups::open(
            root.join("archives"),
            profile
                .protected_document(index.clone(), "retained-keys")
                .unwrap(),
            retention.clone(),
        )
        .unwrap()
    };
    let backups = open();
    let raw = backups.create(&fixture.plan, || true).unwrap();
    let text = backups.create(&text_plan, || true).unwrap();
    assert_eq!(raw.read_until_ms, Some(raw_expires));
    assert_eq!(text.read_until_ms, Some(archived_at + 180 * DAY_MS));
    let stored_ciphertext = root
        .join("archives")
        .join(format!("backup-{}", raw.backup_id))
        .join("envelope.json");
    let bytes = std::fs::read(&stored_ciphertext).unwrap();
    clock.store(raw_expires - 1, Ordering::SeqCst);
    let before = isolated(&root.join("valid-quarantine.db"));
    assert_eq!(
        backups
            .stage(raw.backup_id, &before, || true)
            .unwrap()
            .staged_originals,
        1
    );

    // At the exact boundary the catalogue is temporarily unwritable. The
    // affected key must still be refused, including before scheduled cleanup.
    let held = index.with_extension("held");
    std::fs::rename(&index, &held).unwrap();
    std::fs::create_dir(&index).unwrap();
    clock.store(raw_expires, Ordering::SeqCst);
    let after = isolated(&root.join("expired-quarantine.db"));
    assert!(matches!(
        backups.stage(raw.backup_id, &after, || true),
        Err(LifecycleError::NotAuthorized)
    ));
    assert_eq!(after.memory_seq().unwrap(), 0);
    assert!(
        backups
            .list()
            .unwrap()
            .iter()
            .find(|row| row.backup_id == raw.backup_id)
            .unwrap()
            .invalidation_pending
    );
    assert_eq!(
        backups
            .stage(text.backup_id, &after, || true)
            .unwrap()
            .staged_originals,
        0
    );
    std::fs::remove_dir(&index).unwrap();
    std::fs::rename(&held, &index).unwrap();
    backups.expire_due().unwrap();
    drop(backups);

    let cold = open();
    let rows = cold.list().unwrap();
    assert!(
        rows.iter()
            .find(|row| row.backup_id == raw.backup_id)
            .unwrap()
            .key_invalidated
    );
    assert!(
        !rows
            .iter()
            .find(|row| row.backup_id == text.backup_id)
            .unwrap()
            .key_invalidated
    );
    let inventory = ScopeInventory {
        revision: 1,
        epochs: epochs(),
        sources: vec![],
        copies: vec![],
    };
    let prepared = retention
        .preview_shorten(RunId::new(), 30, &inventory)
        .unwrap();
    assert!(
        retention
            .apply_shorten(&prepared, &inventory, &|| true)
            .unwrap()
            .entries
            .is_empty()
    );
    let new_text_expiry = archived_at + 30 * DAY_MS;
    let scheduled = cold
        .list()
        .unwrap()
        .into_iter()
        .find(|row| row.backup_id == text.backup_id)
        .unwrap();
    assert_eq!(scheduled.read_until_ms, Some(new_text_expiry));
    assert!(!scheduled.key_invalidated);
    clock.store(new_text_expiry, Ordering::SeqCst);
    let before_denied = after.memory_seq().unwrap();
    assert!(matches!(
        cold.stage(text.backup_id, &after, || true),
        Err(LifecycleError::NotAuthorized)
    ));
    assert_eq!(after.memory_seq().unwrap(), before_denied);
    assert!(open().list().unwrap().iter().all(|row| row.key_invalidated));
    assert_eq!(std::fs::read(stored_ciphertext).unwrap(), bytes);
    println!(
        "LIF_BACKUP_EXPIRY raw_before_boundary=1 raw_at_boundary=0 expired_stage_writes=0 key_write_failure_pending=true text_only_retained=true shortened_future_deadline_days=30 before_days=180 cold_invalidated_keys=2 archive_ciphertext_unchanged=true"
    );
}

#[test]
fn authenticated_backup_staging_retains_archive_epoch_and_requires_live_authority() {
    let fixture = plan();
    let key = RecoveryKey::generate();
    let backup = fixture
        .plan
        .write_backup(fixture.temp.path(), &key, || true)
        .unwrap();
    let isolation_path = fixture.temp.path().join("restore-quarantine.db");
    let isolation = isolated(&isolation_path);
    let before = isolation.memory_seq().unwrap();
    assert!(matches!(
        stage_authenticated_backup(&backup.directory, None, &isolation, || true),
        Err(LifecycleError::NotAuthorized)
    ));
    let checks = AtomicUsize::new(0);
    assert!(matches!(
        stage_authenticated_backup(&backup.directory, Some(&key), &isolation, || {
            checks.fetch_add(1, Ordering::Relaxed) < 3
        }),
        Err(LifecycleError::NotAuthorized)
    ));
    assert!(checks.load(Ordering::Relaxed) >= 4);
    assert_eq!(isolation.memory_seq().unwrap(), before);

    let staged =
        stage_authenticated_backup(&backup.directory, Some(&key), &isolation, || true).unwrap();
    assert_eq!(staged.backup_id, backup.backup_id);
    assert_eq!(staged.archive_epochs, fixture.plan.manifest().epochs);
    assert_eq!(staged.export_operation, fixture.plan.manifest().operation);
    assert_eq!(staged.staged_objects, 9);
    assert_eq!(staged.staged_originals, 1);
    drop(isolation);

    let isolation = isolated(&isolation_path);
    let committed = isolation.memory_seq().unwrap();
    assert_eq!(committed, before + 1);
    assert_eq!(
        stage_authenticated_backup(&backup.directory, Some(&key), &isolation, || true).unwrap(),
        staged
    );
    let export = fixture.plan.write(fixture.temp.path()).unwrap();
    let manifest = export.manifest.unwrap();
    assert_eq!(
        import_isolated(manifest.parent().unwrap(), &isolation).unwrap(),
        9
    );
    assert_eq!(isolation.memory_seq().unwrap(), committed);
    let counts = isolation
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT (SELECT count(*) FROM lif_imported_objects),
                        (SELECT count(*) FROM lif_imported_originals),
                        (SELECT count(*) FROM sqlite_master WHERE name IN ('ing_sources', 'tsk_tasks'))",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)),
            )
        })
        .unwrap();
    assert_eq!(counts, (9, 1, 0));
    let original = isolation
        .read_view()
        .query(|db| {
            db.query_row("SELECT body FROM lif_imported_originals", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
        })
        .unwrap();
    assert_eq!(
        sha256(&original),
        fixture.plan.manifest().originals[0].sha256
    );
    println!(
        "LIF_BACKUP_QUARANTINE objects=9 originals=1 persistent_business_tables=0 late_revocation_rolled_back=true restart_replay_commit_delta=0 archive_deletion_epoch={}",
        staged.archive_epochs.deletion
    );
}

#[test]
fn replaying_current_deletions_keeps_independent_records_and_filters_related_objects() {
    let fixture = plan_with_related_report(true);
    let manifest = fixture.plan.manifest();
    let keep = &manifest.targets[1];
    let key = RecoveryKey::generate();
    let copy = fixture
        .plan
        .write_backup(fixture.temp.path(), &key, || true)
        .unwrap();
    let backup = open_backup(&copy.directory, Some(&key)).unwrap();
    let authority = isolated(&fixture.temp.path().join("durable-source-ledger.db"));
    let empty = DeletionCoordinator::durable_checkpoint(&authority.read_view()).unwrap();
    let coordinator = DeletionCoordinator::new(
        authority.module_writer("LIF").unwrap(),
        authority.read_view(),
        Arc::new(ParticipantRegistry::default()),
        Arc::new(|_, _| true),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    let event = EntityId::new();
    let group = format!("source:{}", fixture.first.source.idempotency_key());
    let inventory = ScopeInventory {
        revision: 1,
        epochs: manifest.epochs.clone(),
        copies: vec![],
        sources: vec![
            SourceMembership {
                source: fixture.first.source.clone(),
                use_scope: Some(UseScope::LongTerm),
                canonical_group: group.clone(),
                event_ids: vec![event],
            },
            SourceMembership {
                source: SourceRef {
                    sequence: 2,
                    ..fixture.first.source.clone()
                },
                use_scope: Some(UseScope::LongTerm),
                canonical_group: group,
                event_ids: vec![],
            },
            SourceMembership {
                source: keep.clone(),
                use_scope: Some(UseScope::LongTerm),
                canonical_group: format!("source:{}", keep.idempotency_key()),
                event_ids: vec![],
            },
        ],
    };
    let preview = inventory
        .preview(
            RunId::new(),
            LifecycleSelector::ForgetEvent { event_id: event },
        )
        .unwrap();
    assert_eq!(preview.targets.len(), 2);
    let committed = coordinator
        .begin(
            &inventory,
            &preview,
            &AccessScope {
                grant_id: GrantId::new(),
                epochs: inventory.epochs.clone(),
                allowed_sources: preview.targets.clone(),
                purpose: "explicit replay fixture approval".into(),
            },
        )
        .unwrap();
    assert!(committed.durable_tombstone);
    drop(coordinator);
    let current = DeletionCoordinator::durable_checkpoint(&authority.read_view()).unwrap();
    assert_eq!(current.deletion_epoch, manifest.epochs.deletion + 1);
    let current_epochs = committed.applied_epochs;
    let path = fixture.temp.path().join("control-replayed-copy.db");
    let isolation = isolated(&path);
    let before = isolation.memory_seq().unwrap();
    let replay = |isolation: &Storage, bytes: &[u8]| {
        stage_backup_with_deletion_replay(
            &backup,
            isolation,
            &current_epochs,
            &current.sha256,
            bytes,
            || true,
        )
    };
    let mut tampered = current.replay_bytes().to_vec();
    tampered[0] ^= 1;
    for bytes in [&[][..], empty.replay_bytes(), tampered.as_slice()] {
        assert!(matches!(
            replay(&isolation, bytes),
            Err(LifecycleError::NotAuthorized)
        ));
    }
    let calls = AtomicUsize::new(0);
    assert!(matches!(
        stage_backup_with_deletion_replay(
            &backup,
            &isolation,
            &current_epochs,
            &current.sha256,
            current.replay_bytes(),
            || { calls.fetch_add(1, Ordering::Relaxed) < manifest.objects.len() + 3 }
        ),
        Err(LifecycleError::NotAuthorized)
    ));
    assert!(calls.load(Ordering::Relaxed) > manifest.objects.len() + 3);
    assert_eq!(isolation.memory_seq().unwrap(), before);
    let applied = replay(&isolation, current.replay_bytes()).unwrap();
    assert_eq!((applied.blocked_objects, applied.blocked_originals), (6, 1));
    assert_eq!(
        (
            applied.staged.staged_objects,
            applied.staged.staged_originals
        ),
        (3, 1)
    );
    assert_eq!(applied.staged.archive_epochs, manifest.epochs);
    assert_eq!(applied.current_epochs, current_epochs);
    drop(isolation);
    let isolation = isolated(&path);
    assert_eq!(replay(&isolation, current.replay_bytes()).unwrap(), applied);
    assert_eq!(isolation.memory_seq().unwrap(), before + 1);
    assert!(matches!(
        stage_authenticated_backup(&copy.directory, Some(&key), &isolation, || true),
        Err(LifecycleError::Stale)
    ));
    let objects = isolation
        .read_view()
        .query(|db| {
            db.query_map(
                "SELECT revision_id,sha256,body_json FROM lif_imported_objects",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
        })
        .unwrap();
    assert_eq!(objects.len(), 3);
    for (id, hash, body) in objects {
        let value: PortableObject = serde_json::from_str(&body).unwrap();
        assert_eq!(value.sources, vec![keep.clone()]);
        assert_eq!(id, value.revision.revision_id.to_string());
        assert_eq!(hash, sha256(body.as_bytes()));
        assert_ne!(value.kind, PortableKind::Report);
    }
    let (id, bytes) = isolation
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT revision_id,body FROM lif_imported_originals",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
        })
        .unwrap();
    let original = manifest
        .originals
        .iter()
        .find(|item| item.source == *keep)
        .unwrap();
    assert_eq!(id, original.source_revision.revision_id.to_string());
    assert_eq!(sha256(&bytes), original.sha256);
    let shadow_file = fixture.temp.path().join("receiving-shadow.db");
    let mut registry = MigrationRegistry::default();
    for registration in memoweave_lifecycle::migrations() {
        registry.register(registration).unwrap();
    }
    let open_shadow =
        || Storage::open(&shadow_file, DatabaseKey::from_bytes([141; 32]), &registry).unwrap();
    let shadow = open_shadow();
    let inherited = MigrationDeletion {
        operation: RunId::new(),
        source_epoch: current.deletion_epoch,
        source_sha256: &current.sha256,
        ledger: current.replay_bytes(),
        applied_epochs: Epochs {
            policy: 12,
            deletion: current.deletion_epoch + 1,
        },
    };
    let shadow_before = shadow.memory_seq().unwrap();
    let proposed = DeletionCoordinator::adopt_migration_deletions(&shadow, &inherited, || false);
    assert!(matches!(proposed, Err(LifecycleError::NotAuthorized)));
    assert_eq!(shadow.memory_seq().unwrap(), shadow_before);
    let installed =
        DeletionCoordinator::adopt_migration_deletions(&shadow, &inherited, || true).unwrap();
    assert_eq!(installed.deletion_epoch, inherited.applied_epochs.deletion);
    assert!(!installed.allows_event(event));
    assert!(!installed.allows_source(&fixture.first.source));
    assert!(installed.allows_source(keep));
    assert_eq!(shadow.memory_seq().unwrap(), shadow_before + 1);
    drop(shadow);
    let shadow = open_shadow();
    let resumed =
        DeletionCoordinator::adopt_migration_deletions(&shadow, &inherited, || true).unwrap();
    assert_eq!(resumed.sha256, installed.sha256);
    assert_eq!(shadow.memory_seq().unwrap(), shadow_before + 1);
    let normal = DeletionCoordinator::new(
        shadow.module_writer("LIF").unwrap(),
        shadow.read_view(),
        Arc::new(ParticipantRegistry::default()),
        Arc::new(|_, _| true),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    assert_eq!(normal.deletion_epoch(), inherited.applied_epochs.deletion);
    assert!(!normal.allows_source(&fixture.first.source));
    assert!(!normal.allows_binary(&fixture.first.source));
    assert!(!normal.allows_migrated_event(event));
    assert!(!normal.allows_canonical_group(&format!(
        "source:{}",
        fixture.first.source.idempotency_key()
    )));
    assert!(normal.allows_source(keep));
    assert!(
        normal
            .device_deletions(fixture.first.source.device_id, normal.deletion_epoch())
            .unwrap()
            .is_none()
    );
    let received_inventory = ScopeInventory {
        revision: 1,
        epochs: inherited.applied_epochs.clone(),
        sources: vec![inventory.sources.last().unwrap().clone()],
        copies: vec![],
    };
    let local = received_inventory
        .preview(
            RunId::new(),
            LifecycleSelector::OriginalBinary {
                sources: vec![keep.clone()],
            },
        )
        .unwrap();
    let local = normal
        .begin(
            &received_inventory,
            &local,
            &AccessScope {
                grant_id: GrantId::new(),
                epochs: inherited.applied_epochs.clone(),
                allowed_sources: vec![keep.clone()],
                purpose: "new receiver original-only deletion".into(),
            },
        )
        .unwrap();
    let combined = DeletionCoordinator::durable_checkpoint(&shadow.read_view()).unwrap();
    assert_eq!(
        combined.deletion_epoch,
        inherited.applied_epochs.deletion + 1
    );
    assert_eq!(combined.deletion_epoch, local.applied_epochs.deletion);
    assert!(!combined.allows_event(event) && !combined.allows_source(&fixture.first.source));
    assert!(combined.allows_source(keep) && !combined.allows_original(keep));
    println!(
        "LIF_INHERITED_DELETIONS source_epoch={} receiver_epoch={} cold_retries_write=0 host_source_denied=true event_and_canonical_group_denied=true unrelated_source_preserved=true inherited_cleanup_receipts=0 native_binary_only_deletion_preserves_text=true",
        inherited.source_epoch,
        normal.deletion_epoch()
    );
    authority
        .module_writer("LIF")
        .unwrap()
        .command(
            &memoweave_storage::CommandSpec {
                idempotency_key: "lif:replay-fixture:missing-denial".into(),
                input_hash: sha256(b"remove one fixture projection row"),
                epochs: current_epochs.clone(),
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                assert_eq!(
                    tx.execute(
                        "DELETE FROM lif_denials WHERE source_key=?1",
                        [fixture.first.source.idempotency_key()],
                    )?,
                    1
                );
                Ok(serde_json::Value::Null)
            },
        )
        .unwrap();
    assert!(matches!(
        DeletionCoordinator::durable_checkpoint(&authority.read_view()),
        Err(LifecycleError::Invalid)
    ));
    println!(
        "LIF_DELETION_REPLAY archive_objects=9 retained_objects=3 denied_objects=6 retained_originals=1 denied_originals=1 forget_group_members=2 related_report_denied=true retained_hashes_preserved=true old_or_missing_controls_writes=0 revoked_commit_writes=0 cold_retry_writes=0 raw_reimport_denied=true missing_projected_denial_rejected=true"
    );
}

#[test]
#[ignore = "child-only independent portable recovery probe, invoked by parent test"]
fn recovery_probe_child() {
    let Some(directory) = std::env::var_os("MEMOWEAVE_TEST_RECOVERY_BACKUP") else {
        return;
    };
    let path = std::env::var_os("MEMOWEAVE_TEST_RECOVERY_KEY").unwrap();
    let raw = zeroize::Zeroizing::new(std::fs::read(path).unwrap());
    let key = RecoveryKey::from_bytes(raw.as_slice().try_into().unwrap());
    let result = open_backup(Path::new(&directory), Some(&key)).unwrap();
    assert_eq!(result.manifest().objects.len(), 9);
    println!("LIF_RECOVERY_CHILD independent_process=true objects=9 profile_key_required=false");
}
#[test]
fn changed_scope_and_late_revocation_never_publish_complete_export_or_backup() {
    let f = plan();
    f.allowed.store(false, Ordering::SeqCst);
    assert!(f.plan.write(f.temp.path()).is_err());
    assert!(
        f.plan
            .write_backup(f.temp.path(), &RecoveryKey::generate(), || true)
            .is_err()
    );
    assert!(
        f.source
            .current(&f.first.source, &UseScope::LongTerm)
            .is_err()
    );
    let f = plan();
    let count = std::sync::atomic::AtomicUsize::new(0);
    assert!(
        f.plan
            .write_backup(f.temp.path(), &RecoveryKey::generate(), || count
                .fetch_add(1, Ordering::SeqCst)
                < 2)
            .is_err()
    );
    assert!(!std::fs::read_dir(f.temp.path()).unwrap().any(|x| {
        x.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("backup-")
    }));
}
#[test]
fn tampered_manifest_path_and_object_body_fail_before_isolated_import_commit() {
    let f = plan();
    let result = f.plan.write(f.temp.path()).unwrap();
    let path = result.manifest.unwrap();
    let mut manifest = f.plan.manifest().clone();
    manifest.objects[0].relative_path = "../main.db".into();
    std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let db = isolated(&f.temp.path().join("isolated.db"));
    assert!(import_isolated(&result.directory, &db).is_err());
    assert_eq!(db.memory_seq().unwrap(), 0);
    std::fs::write(&path, serde_json::to_vec(f.plan.manifest()).unwrap()).unwrap();
    let object = result
        .directory
        .join(&f.plan.manifest().objects[0].relative_path);
    let mut bytes = std::fs::read(&object).unwrap();
    bytes[0] ^= 1;
    std::fs::write(object, bytes).unwrap();
    assert!(import_isolated(&result.directory, &db).is_err());
    assert_eq!(db.memory_seq().unwrap(), 0);
}
