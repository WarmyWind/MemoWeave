use memoweave_domain::{DeviceId, Epochs, RunId, SourceRef, StreamId};
use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
use memoweave_sync::{
    ControlVersion, PurgeScope,
    purge_ledger::{self, PurgeLedger},
};

#[test]
fn exact_device_shards_require_a_live_receipt_and_survive_reopen() {
    let folder = tempfile::tempdir().unwrap();
    let mut schema = MigrationRegistry::default();
    for migration in [
        memoweave_sync::device_trust::migration(),
        memoweave_sync::transfers::migration(),
        memoweave_sync::control_ledger::migration(),
        memoweave_sync::control_ledger::capture_authority_migration(),
        purge_ledger::migration(),
    ] {
        schema.register(migration).unwrap();
    }
    let open = || {
        Storage::open(
            folder.path().join("main.db"),
            DatabaseKey::from_bytes([52; 32]),
            &schema,
        )
        .unwrap()
    };
    let device = DeviceId::new();
    let stream = StreamId::new();
    let operation = RunId::new();
    let sources = (1..=1025)
        .map(|sequence| SourceRef {
            device_id: device,
            stream_id: stream,
            sequence,
        })
        .collect::<Vec<_>>();
    let deletion = || std::iter::once((operation, PurgeScope::BinaryOnly, sources.as_slice()));
    let control = ControlVersion {
        version: 7,
        epochs: Epochs {
            policy: 1,
            deletion: 2,
        },
    };

    let profile = open();
    let ledger =
        PurgeLedger::open(profile.module_writer("SYN").unwrap(), &profile.read_view()).unwrap();
    let first = ledger.pending(device, 1, deletion()).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].sources, sources[..1024]);
    assert_eq!(
        ledger
            .confirmed_targets(device, 1, operation, &sources)
            .unwrap(),
        0
    );
    assert!(matches!(first[0].scope, PurgeScope::BinaryOnly));
    assert!(ledger.pending(DeviceId::new(), 1, deletion()).is_err());
    let receipt = [first[0].operation_id];
    assert!(
        ledger
            .confirm(device, 1, &control, &receipt, || false)
            .is_err()
    );
    assert_eq!(
        ledger.pending(device, 1, deletion()).unwrap()[0].operation_id,
        receipt[0]
    );
    ledger
        .confirm(device, 1, &control, &receipt, || true)
        .unwrap();
    let memory = profile.memory_seq().unwrap();
    ledger
        .confirm(device, 1, &control, &receipt, || true)
        .unwrap();
    assert_eq!(profile.memory_seq().unwrap(), memory);
    drop(ledger);
    drop(profile);

    let profile = open();
    let ledger =
        PurgeLedger::open(profile.module_writer("SYN").unwrap(), &profile.read_view()).unwrap();
    let next = ledger.pending(device, 1, deletion()).unwrap();
    assert_eq!(next.len(), 1);
    assert_ne!(next[0].operation_id, receipt[0]);
    assert_eq!(next[0].sources, sources[1024..]);
    assert_eq!(ledger.confirmed_count(device, 1).unwrap(), 1);
    assert_eq!(ledger.confirmed_count(device, 2).unwrap(), 0);
    assert_eq!(
        ledger
            .confirmed_targets(device, 1, operation, &sources)
            .unwrap(),
        1024
    );
    assert_eq!(
        ledger
            .confirmed_targets(device, 2, operation, &sources)
            .unwrap(),
        0
    );
    assert_eq!(
        ledger
            .confirmed_targets(device, 1, RunId::new(), &sources)
            .unwrap(),
        0
    );
    assert_eq!(
        ledger.pending(device, 2, deletion()).unwrap()[0].operation_id,
        receipt[0]
    );
    let next_control = ControlVersion {
        version: 8,
        ..control
    };
    ledger
        .confirm(device, 1, &next_control, &[next[0].operation_id], || true)
        .unwrap();
    assert!(ledger.pending(device, 1, deletion()).unwrap().is_empty());
    assert_eq!(
        ledger
            .confirmed_targets(device, 1, operation, &sources)
            .unwrap(),
        1025
    );
}
