//! Real SQLCipher denial journal with explicit contract cleanup ports. Actual
//! ING/MEM/UND/RET physical adapters are verified by the separate integration.
use memoweave_domain::{ports::*, *};
use memoweave_lifecycle::*;
use memoweave_storage::{MigrationRegistry, ProfileKey, Storage};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
struct Port {
    id: &'static str,
    block: Option<Arc<(Mutex<bool>, Condvar)>>,
    entered: Option<mpsc::Sender<()>>,
    calls: AtomicUsize,
}
impl LifecycleParticipant for Port {
    fn module_id(&self) -> &'static str {
        self.id
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: true,
            invalidate: true,
            cleanup: true,
            export: true,
            reassess: true,
            binary_only: true,
        }
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(entered) = &self.entered {
            entered.send(()).unwrap();
        }
        if let Some(block) = &self.block {
            let (lock, cv) = block.as_ref();
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cv.wait(released).unwrap();
            }
        }
        Ok(LifecycleReceipt {
            module_id: self.id.into(),
            operation_id: c.operation_id,
            applied_epochs: c.scope.epochs.clone(),
            remaining: 0,
            complete: true,
        })
    }
}
fn db(path: &std::path::Path) -> Storage {
    let mut r = MigrationRegistry::default();
    r.register(migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([99; 16]), [100; 32]);
    Storage::open(path.join("main.db"), key.database_key().unwrap(), &r).unwrap()
}
fn inventory() -> ScopeInventory {
    ScopeInventory {
        revision: 1,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        sources: vec![SourceMembership {
            use_scope: Some(memoweave_policy::UseScope::LongTerm),
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            canonical_group: "canonical:deleted-event".into(),
            event_ids: vec![EntityId::new()],
        }],
        copies: vec![],
    }
}
fn approval(p: &LifecyclePreview) -> AccessScope {
    AccessScope {
        grant_id: GrantId::new(),
        epochs: p.epochs.clone(),
        allowed_sources: p.targets.clone(),
        purpose: "human-readable-text-must-not-enter-journal".into(),
    }
}
fn registry(
    block: Option<Arc<(Mutex<bool>, Condvar)>>,
    entered: Option<mpsc::Sender<()>>,
) -> Arc<ParticipantRegistry> {
    let mut r = ParticipantRegistry::default();
    for id in ["ING", "MEM", "UND", "RET"] {
        r.register(Arc::new(Port {
            id,
            block: if id == "ING" { block.clone() } else { None },
            entered: if id == "ING" { entered.clone() } else { None },
            calls: AtomicUsize::new(0),
        }))
        .unwrap();
    }
    Arc::new(r)
}

#[test]
fn registered_additional_owner_is_not_omitted_from_whole_source_or_binary_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let storage = db(dir.path());
    let mut participants = ParticipantRegistry::default();
    let extra = Arc::new(Port {
        id: "IDN",
        block: None,
        entered: None,
        calls: AtomicUsize::new(0),
    });
    for id in ["ING", "MEM", "UND", "RET"] {
        participants
            .register(Arc::new(Port {
                id,
                block: None,
                entered: None,
                calls: AtomicUsize::new(0),
            }))
            .unwrap();
    }
    participants.register(extra.clone()).unwrap();
    let life = DeletionCoordinator::new(
        storage.module_writer("LIF").unwrap(),
        storage.read_view(),
        Arc::new(participants),
        Arc::new(|_, _| true),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    let mut inv = inventory();
    let source = inv.sources[0].source.clone();
    let p = inv
        .preview(
            RunId::new(),
            LifecycleSelector::OriginalBinary {
                sources: vec![source.clone()],
            },
        )
        .unwrap();
    let binary = life.begin(&inv, &p, &approval(&p)).unwrap();
    assert!(binary.local_complete);
    assert_eq!(binary.receipts.len(), 5);
    assert_eq!(extra.calls.load(Ordering::SeqCst), 1);
    inv.epochs = binary.applied_epochs;
    inv.revision += 1;
    let p = inv
        .preview(RunId::new(), LifecycleSelector::OneSource { source })
        .unwrap();
    let all = life.begin(&inv, &p, &approval(&p)).unwrap();
    assert!(all.local_complete);
    assert_eq!(all.receipts.len(), 5);
    assert_eq!(extra.calls.load(Ordering::SeqCst), 2);
}
#[test]
fn committed_denial_is_immediately_readable_while_cleanup_is_blocked_and_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let store = db(dir.path());
    let mut catalog = inventory();
    for kind in [
        CopyKind::PairedDevice {
            device_id: DeviceId::new(),
            online: false,
        },
        CopyKind::IndependentExport,
    ] {
        catalog.copies.push(CopyRecord {
            id: RunId::new(),
            kind,
            sources: vec![catalog.sources[0].source.clone()],
        });
    }
    let preview = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::ForgetEvent {
                event_id: catalog.sources[0].event_ids[0],
            },
        )
        .unwrap();
    let permit = approval(&preview);
    let block = Arc::new((Mutex::new(false), Condvar::new()));
    let (sent, entered) = mpsc::channel();
    let engine = Arc::new(
        DeletionCoordinator::new(
            store.module_writer("LIF").unwrap(),
            store.read_view(),
            registry(Some(block.clone()), Some(sent)),
            Arc::new(|_, _| true),
            Arc::new(|_| Ok(())),
        )
        .unwrap(),
    );
    let e = engine.clone();
    let p = preview.clone();
    let worker = std::thread::spawn(move || e.begin(&catalog, &p, &permit).unwrap());
    entered
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    assert!(!engine.allows_source(&preview.targets[0]));
    assert!(!engine.allows_binary(&preview.targets[0]));
    assert!(!engine.allows_canonical_group("canonical:deleted-event"));
    assert_eq!(engine.deletion_epoch(), 2);
    let count = store
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM lif_operations", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(count, 1);
    let pending = engine.progress(preview.operation_id).unwrap().unwrap();
    assert!(pending.durable_tombstone && !pending.local_complete);
    assert!(pending.pending_modules.iter().any(|owner| owner == "ING"));
    assert_eq!(
        pending.copies[0].disposition,
        CopyDisposition::PendingDeviceAcknowledgement
    );
    assert_eq!(
        pending.copies[1].disposition,
        CopyDisposition::OutsideManagedBoundary
    );
    let raw = store
        .read_view()
        .query(|c| {
            c.query_row("SELECT command_json FROM lif_operations", [], |r| {
                r.get::<_, String>(0)
            })
        })
        .unwrap();
    assert!(!raw.contains("human-readable-text"));
    *block.0.lock().unwrap() = true;
    block.1.notify_all();
    let result = worker.join().unwrap();
    assert!(result.durable_tombstone && result.local_complete);
    drop(engine);
    drop(store);
    let reopened = db(dir.path());
    let reopened_ports = registry(None, None);
    let engine = DeletionCoordinator::new(
        reopened.module_writer("LIF").unwrap(),
        reopened.read_view(),
        reopened_ports,
        Arc::new(|_, _| true),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    assert!(!engine.allows_source(&preview.targets[0]));
    assert_eq!(engine.deletion_epoch(), 2);
    let rounds = engine.recent(10).unwrap();
    assert_eq!(rounds.len(), 1);
    assert_eq!(rounds[0].operation_id, preview.operation_id);
    assert!(rounds[0].local_complete);
    assert_eq!(rounds[0].receipts.len(), 4);
    assert_eq!(
        rounds[0].copies[0].disposition,
        CopyDisposition::PendingDeviceAcknowledgement
    );
    assert_eq!(
        rounds[0].copies[1].disposition,
        CopyDisposition::OutsideManagedBoundary
    );
    let seq = reopened.memory_seq().unwrap();
    assert!(engine.resume(preview.operation_id).unwrap().local_complete);
    assert_eq!(reopened.memory_seq().unwrap(), seq);
    assert!(engine.progress(RunId::new()).unwrap().is_none());
    println!(
        "LIF_JOURNAL real_sqlcipher=true blocked_contract_cleanup=true durable_before_cleanup=true reopened_denied=true"
    );
}
#[test]
fn failed_runtime_invalidation_stays_pending_and_missing_cleanup_never_reports_complete() {
    let dir = tempfile::tempdir().unwrap();
    let store = db(dir.path());
    let catalog = inventory();
    let p = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::OriginalBinary {
                sources: vec![catalog.sources[0].source.clone()],
            },
        )
        .unwrap();
    let permit = approval(&p);
    let flushed = Arc::new(AtomicBool::new(false));
    let f = flushed.clone();
    let engine = DeletionCoordinator::new(
        store.module_writer("LIF").unwrap(),
        store.read_view(),
        registry(None, None),
        Arc::new(|_, _| true),
        Arc::new(move |c| {
            if f.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(DomainError {
                    code: ErrorCode::Internal,
                    message_key: "fixture.delayed-invalidation".into(),
                    retryable: true,
                    trace_id: c.operation_id,
                    field: None,
                })
            }
        }),
    )
    .unwrap();
    let result = engine.begin(&catalog, &p, &permit).unwrap();
    assert!(result.durable_tombstone && !result.local_complete && !result.runtime_invalidated);
    assert!(engine.allows_source(&p.targets[0]));
    assert!(!engine.allows_binary(&p.targets[0]));
    flushed.store(true, Ordering::SeqCst);
    assert!(engine.resume(p.operation_id).unwrap().local_complete);
    let before = store.memory_seq().unwrap();
    engine.begin(&catalog, &p, &permit).unwrap();
    assert_eq!(store.memory_seq().unwrap(), before);
    let missing = DeletionCoordinator::new(
        store.module_writer("LIF").unwrap(),
        store.read_view(),
        Arc::new(ParticipantRegistry::default()),
        Arc::new(|_, _| true),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    assert!(!missing.resume(p.operation_id).unwrap().local_complete);
}
#[test]
fn unauthorized_scope_or_changed_preview_never_installs_a_denial() {
    let dir = tempfile::tempdir().unwrap();
    let store = db(dir.path());
    let catalog = inventory();
    let p = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: catalog.sources[0].source.clone(),
            },
        )
        .unwrap();
    let engine = DeletionCoordinator::new(
        store.module_writer("LIF").unwrap(),
        store.read_view(),
        registry(None, None),
        Arc::new(|_, _| false),
        Arc::new(|_| panic!("no flush without authority")),
    )
    .unwrap();
    assert!(engine.begin(&catalog, &p, &approval(&p)).is_err());
    assert!(engine.allows_source(&p.targets[0]));
    assert_eq!(engine.deletion_epoch(), 1);
    assert_eq!(store.memory_seq().unwrap(), 0);
}

#[test]
fn stale_storage_sequence_rejects_confirmed_preview_before_live_or_durable_denial() {
    let dir = tempfile::tempdir().unwrap();
    let store = db(dir.path());
    let mut catalog = inventory();
    let mut other = catalog.sources[0].clone();
    other.source.stream_id = StreamId::new();
    catalog.sources.push(other);
    let stale = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: catalog.sources[0].source.clone(),
            },
        )
        .unwrap();
    let fresh = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: catalog.sources[1].source.clone(),
            },
        )
        .unwrap();
    let engine = DeletionCoordinator::new(
        store.module_writer("LIF").unwrap(),
        store.read_view(),
        registry(None, None),
        Arc::new(|_, _| true),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    let reviewed_seq = store.memory_seq().unwrap();
    store
        .module_writer("LIF")
        .unwrap()
        .command(
            &memoweave_storage::CommandSpec {
                idempotency_key: "fixture:unrelated-catalog-commit".into(),
                input_hash: "e".repeat(64),
                epochs: catalog.epochs.clone(),
                compare_and_swap: vec![],
            },
            || Ok(()),
            |_| Ok(serde_json::json!(true)),
        )
        .unwrap();
    assert!(matches!(
        engine.begin_at_memory_seq(&catalog, &stale, &approval(&stale), reviewed_seq),
        Err(LifecycleError::Stale)
    ));
    assert!(engine.allows_source(&stale.targets[0]));
    assert!(engine.progress(stale.operation_id).unwrap().is_none());
    assert_eq!(engine.deletion_epoch(), 1);
    let head = store.memory_seq().unwrap();
    assert_eq!(head, 1);
    let applied = engine
        .begin_at_memory_seq(&catalog, &fresh, &approval(&fresh), head)
        .unwrap();
    assert!(applied.local_complete && !engine.allows_source(&fresh.targets[0]));
    let committed = store.memory_seq().unwrap();
    assert!(engine.resume(fresh.operation_id).unwrap().local_complete);
    assert_eq!(store.memory_seq().unwrap(), committed);
}
#[test]
fn temporary_or_unknown_source_scopes_never_enter_the_durable_deletion_ledger() {
    for scope in [
        None,
        Some(memoweave_policy::UseScope::RunOnly {
            run_id: RunId::new(),
        }),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = db(dir.path());
        let mut catalog = inventory();
        catalog.sources[0].use_scope = scope;
        let p = catalog
            .preview(
                RunId::new(),
                LifecycleSelector::OneSource {
                    source: catalog.sources[0].source.clone(),
                },
            )
            .unwrap();
        let engine = DeletionCoordinator::new(
            store.module_writer("LIF").unwrap(),
            store.read_view(),
            registry(None, None),
            Arc::new(|_, _| true),
            Arc::new(|_| panic!("temporary deletion must use volatile end_run")),
        )
        .unwrap();
        assert!(engine.begin(&catalog, &p, &approval(&p)).is_err());
        assert!(engine.allows_source(&p.targets[0]));
        assert_eq!(store.memory_seq().unwrap(), 0);
    }
}
