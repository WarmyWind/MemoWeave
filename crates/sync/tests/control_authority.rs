use memoweave_domain::{DeviceId, Epochs, TimeMark};
use memoweave_policy::DesiredState;
use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
use memoweave_sync::{
    ControlVersion, SourceControl,
    cache_receipts::{self, CacheReceiptLedger, CacheReceipts},
    control_ledger::{self, ControlAuthority, ControlLedger},
    transfers,
};

fn schema() -> MigrationRegistry {
    let mut schema = MigrationRegistry::default();
    for migration in [
        memoweave_sync::device_trust::migration(),
        transfers::migration(),
        control_ledger::migration(),
        control_ledger::capture_authority_migration(),
        memoweave_sync::purge_ledger::migration(),
        transfers::recording_lookup_migration(),
        cache_receipts::migration(),
    ] {
        schema.register(migration).unwrap();
    }
    schema
}

fn authority(epochs: &Epochs, retention_revision: u64) -> ControlAuthority {
    ControlAuthority { epochs: epochs.clone(), stop_operation: None, retention_revision }
}

#[test]
fn phone_cache_receipts_keep_independent_revisions_and_never_cross_trust_generations() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("main.db");
    let schema = schema();
    let open = || Storage::open(&path, DatabaseKey::from_bytes([76; 32]), &schema).unwrap();
    let ledger = |db: &Storage| CacheReceiptLedger::new(db.module_writer("SYN").unwrap(), db.read_view());
    let db = open();
    let receipts = ledger(&db);
    let device = DeviceId::new();
    let earlier = ControlVersion { version: 5, epochs: Epochs { policy: 4, deletion: 2 } };
    let later = ControlVersion { version: 7, epochs: earlier.epochs.clone() };
    let tasks = CacheReceipts { tasks: true, timeline: false };
    let timeline = CacheReceipts { tasks: false, timeline: true };
    let both = CacheReceipts { tasks: true, timeline: true };
    assert!(receipts.confirm(device, 1, 2, &earlier, both, || false).is_err());
    assert_eq!(receipts.confirmed(device, 1, 2).unwrap(), CacheReceipts::default());
    receipts.confirm(device, 1, 2, &earlier, timeline, || true).unwrap();
    assert_eq!(receipts.confirmed(device, 1, 2).unwrap(), timeline);
    receipts.confirm(device, 1, 2, &earlier, tasks, || true).unwrap();
    assert_eq!(receipts.confirmed(device, 1, 2).unwrap(), both);
    let committed = db.memory_seq().unwrap();
    receipts.confirm(device, 1, 2, &earlier, both, || true).unwrap();
    assert_eq!(db.memory_seq().unwrap(), committed);

    receipts.confirm(device, 1, 3, &later, tasks, || true).unwrap();
    assert_eq!(receipts.confirmed(device, 1, 3).unwrap(), tasks);
    assert_eq!(receipts.confirmed(device, 1, 2).unwrap(), both);
    assert_eq!(receipts.confirmed(device, 2, 2).unwrap(), CacheReceipts::default());
    assert_eq!(receipts.confirmed(DeviceId::new(), 1, 2).unwrap(), CacheReceipts::default());
    drop(receipts);
    drop(db);

    let db = open();
    let receipts = ledger(&db);
    assert_eq!(receipts.confirmed(device, 1, 2).unwrap(), both);
    assert_eq!(receipts.confirmed(device, 1, 3).unwrap(), tasks);
}

#[test]
fn only_the_applied_capture_version_authorizes_original_cache_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let schema = schema();
    let open = || {
        Storage::open(
            temp.path().join("main.db"),
            DatabaseKey::from_bytes([73; 32]),
            &schema,
        )
        .unwrap()
    };
    let storage = open();
    let ledger =
        ControlLedger::open(storage.module_writer("SYN").unwrap(), &storage.read_view()).unwrap();
    let device = DeviceId::new();
    let epochs = Epochs {
        policy: 3,
        deletion: 2,
    };
    let active = SourceControl {
        source_id: transfers::phone_microphone(device).id,
        desired: DesiredState::Active,
        active_until: Some(TimeMark {
            utc: chrono::Utc::now() + chrono::Duration::minutes(15),
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        }),
    };
    assert!(
        ledger
            .resolve(
                device,
                authority(&epochs, 1),
                vec![active.clone()],
                vec![],
                None,
                || true,
            )
            .is_err()
    );
    let capture = ledger
        .resolve(device, authority(&epochs, 1), vec![active], vec![], Some(4), || true)
        .unwrap()
        .control;
    assert!(!ledger.authorizes_capture(device, 4, &capture));
    assert!(
        ledger
            .confirm_capture(device, 3, &capture, || true)
            .is_err()
    );
    assert!(
        ledger
            .confirm_capture(device, 4, &capture, || false)
            .is_err()
    );
    assert!(!ledger.authorizes_capture(device, 4, &capture));
    ledger
        .confirm_capture(device, 4, &capture, || true)
        .unwrap();
    let confirmed_seq = storage.memory_seq().unwrap();
    ledger
        .confirm_capture(device, 4, &capture, || true)
        .unwrap();
    assert_eq!(storage.memory_seq().unwrap(), confirmed_seq);
    let paused = SourceControl {
        source_id: transfers::phone_microphone(device).id,
        desired: DesiredState::Paused,
        active_until: None,
    };
    let next = ledger
        .resolve(device, authority(&epochs, 1), vec![paused.clone()], vec![], None, || true)
        .unwrap()
        .control;
    assert!(next.version > capture.version);
    assert!(!ledger.authorizes_capture(device, 4, &next));
    drop(ledger);
    drop(storage);

    let storage = open();
    let ledger =
        ControlLedger::open(storage.module_writer("SYN").unwrap(), &storage.read_view()).unwrap();
    assert!(ledger.authorizes_capture(device, 4, &capture));
    assert!(!ledger.authorizes_capture(device, 5, &capture));
    assert!(!ledger.authorizes_capture(DeviceId::new(), 4, &capture));
    let mut altered = capture;
    altered.epochs.policy += 1;
    assert!(!ledger.authorizes_capture(device, 4, &altered));
    assert_eq!(
        ledger
            .resolve(
                device,
                authority(&next.epochs, 1),
                vec![paused],
                vec![],
                None,
                || true,
            )
            .unwrap()
            .control,
        next
    );
}

#[test]
fn committed_retention_revision_advances_control_without_changing_epochs() {
    let temp = tempfile::tempdir().unwrap();
    let schema = schema();
    let open = || {
        Storage::open(temp.path().join("main.db"), DatabaseKey::from_bytes([74; 32]), &schema)
            .unwrap()
    };
    let load = |storage: &Storage| {
        ControlLedger::open(storage.module_writer("SYN").unwrap(), &storage.read_view()).unwrap()
    };
    let device = DeviceId::new();
    let epochs = Epochs { policy: 3, deletion: 2 };
    let paused = SourceControl {
        source_id: transfers::phone_microphone(device).id,
        desired: DesiredState::Paused,
        active_until: None,
    };
    let resolve = |ledger: &ControlLedger, revision, current| {
        ledger.resolve(device, authority(&epochs, revision), vec![paused.clone()], vec![], None, || current)
            .map(|snapshot| snapshot.control)
    };
    let storage = open();
    let ledger = load(&storage);
    let before = resolve(&ledger, 1, true).unwrap();
    assert!(resolve(&ledger, 2, false).is_err());
    assert_eq!(resolve(&ledger, 1, true).unwrap(), before);
    let after = resolve(&ledger, 2, true).unwrap();
    assert_eq!(after.version, before.version + 1);
    assert_eq!(after.epochs, before.epochs);
    assert!(resolve(&ledger, 1, false).is_err());
    drop(ledger);
    drop(storage);

    let storage = open();
    let ledger = load(&storage);
    let seq = storage.memory_seq().unwrap();
    assert_eq!(resolve(&ledger, 2, true).unwrap(), after);
    assert!(resolve(&ledger, 2, false).is_err());
    assert_eq!(storage.memory_seq().unwrap(), seq);
}
