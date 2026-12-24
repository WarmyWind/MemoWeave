//! Selector/registration contracts; these ports are deliberate test doubles.
use memoweave_domain::{ports::*, *};
use memoweave_lifecycle::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
fn source(device: DeviceId, stream: StreamId, n: u64) -> SourceRef {
    SourceRef {
        device_id: device,
        stream_id: stream,
        sequence: n,
    }
}
fn inventory() -> (ScopeInventory, EntityId, Vec<SourceRef>) {
    let device = DeviceId::new();
    let stream = StreamId::new();
    let event = EntityId::new();
    let sources = vec![
        source(device, stream, 1),
        source(DeviceId::new(), stream, 1),
        source(device, stream, 2),
        source(device, stream, 3),
    ];
    let catalog = ScopeInventory {
        revision: 1,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        sources: sources
            .iter()
            .enumerate()
            .map(|(i, s)| SourceMembership {
                source: s.clone(),
                use_scope: Some(memoweave_policy::UseScope::LongTerm),
                canonical_group: if i < 3 {
                    "canonical-same-observation"
                } else {
                    "independent-feedback"
                }
                .into(),
                event_ids: if i == 0 {
                    vec![event]
                } else if i == 3 {
                    vec![EntityId::new()]
                } else {
                    vec![]
                },
            })
            .collect(),
        copies: vec![
            CopyRecord {
                id: RunId::new(),
                kind: CopyKind::PrimaryManaged,
                sources: vec![sources[0].clone()],
            },
            CopyRecord {
                id: RunId::new(),
                kind: CopyKind::PairedDevice {
                    device_id: DeviceId::new(),
                    online: false,
                },
                sources: vec![sources[1].clone()],
            },
            CopyRecord {
                id: RunId::new(),
                kind: CopyKind::ManagedBackup,
                sources: sources.clone(),
            },
            CopyRecord {
                id: RunId::new(),
                kind: CopyKind::IndependentExport,
                sources: vec![sources[0].clone()],
            },
        ],
    };
    (catalog, event, sources)
}
#[test]
fn binary_one_source_whole_event_revoke_and_export_have_different_exact_scopes() {
    let (catalog, event, sources) = inventory();
    let binary = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::OriginalBinary {
                sources: vec![sources[0].clone()],
            },
        )
        .unwrap();
    assert_eq!(binary.targets, vec![sources[0].clone()]);
    assert_eq!(binary.artifacts, LifecycleArtifacts::BinaryOnly);
    let one = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: sources[0].clone(),
            },
        )
        .unwrap();
    assert_eq!(one.targets, vec![sources[0].clone()]);
    assert_eq!(one.artifacts, LifecycleArtifacts::AllArtifacts);
    let all = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::ForgetEvent { event_id: event },
        )
        .unwrap();
    assert_eq!(all.targets.len(), 3);
    assert!(sources[..3].iter().all(|s| all.targets.contains(s)));
    assert!(!all.targets.contains(&sources[3]));
    let revoke = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::RevokeMemory {
                sources: vec![sources[0].clone()],
            },
        )
        .unwrap();
    assert_eq!(revoke.targets, one.targets);
    let export = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::Export {
                sources: vec![sources[0].clone()],
            },
        )
        .unwrap();
    assert!(
        export
            .copies
            .iter()
            .all(|c| c.disposition == CopyDisposition::ReadOnlyExport)
    );
    catalog.check_preview(&all).unwrap();
    println!(
        "LIF_SELECTORS cases=5 same_event_sources=3 independent_feedback_preserved=1 binary_does_not_select_text=true"
    );
}
#[test]
fn offline_device_backup_and_independent_export_never_claim_wiped() {
    let (catalog, event, _) = inventory();
    let p = catalog
        .preview(
            RunId::new(),
            LifecycleSelector::ForgetEvent { event_id: event },
        )
        .unwrap();
    assert_eq!(p.copies.len(), 4);
    for d in [
        CopyDisposition::PendingLocalCleanup,
        CopyDisposition::PendingDeviceAcknowledgement,
        CopyDisposition::PendingBackupRewriteOrInvalidation,
        CopyDisposition::OutsideManagedBoundary,
    ] {
        assert!(p.copies.iter().any(|c| c.disposition == d));
    }
    let mut changed = catalog.clone();
    changed.revision += 1;
    assert!(changed.check_preview(&p).is_err());
    let mut forged = p;
    forged.targets.pop();
    assert!(catalog.check_preview(&forged).is_err());
}
struct ContractPort {
    caps: LifecycleCapabilities,
    enabled: AtomicBool,
}
impl LifecycleParticipant for ContractPort {
    fn module_id(&self) -> &'static str {
        "TST"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let mut c = self.caps.clone();
        c.cleanup &= self.enabled.load(Ordering::SeqCst);
        c
    }
    fn apply(&self, _: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        panic!("contract-only preview must not clean physical content")
    }
}
#[test]
fn every_missing_lifecycle_capability_blocks_new_persistent_type_and_lost_capability_blocks_reuse()
{
    let complete = LifecycleCapabilities {
        contract_version: 2,
        dependencies: true,
        invalidate: true,
        cleanup: true,
        export: true,
        reassess: true,
        binary_only: true,
    };
    let kind = || DerivedType {
        name: "test.derived".into(),
        owner: "TST",
        includes_original_binary: true,
    };
    let mut unknown = ParticipantRegistry::default();
    assert!(unknown.enable_persistent_type(kind()).is_err());
    assert!(unknown.require_persistent("unknown").is_err());
    for missing in 0..7 {
        let mut caps = complete.clone();
        match missing {
            0 => caps.contract_version = 1,
            1 => caps.dependencies = false,
            2 => caps.invalidate = false,
            3 => caps.cleanup = false,
            4 => caps.export = false,
            5 => caps.reassess = false,
            _ => caps.binary_only = false,
        };
        let mut registry = ParticipantRegistry::default();
        registry
            .register(Arc::new(ContractPort {
                caps,
                enabled: AtomicBool::new(true),
            }))
            .unwrap();
        assert!(registry.enable_persistent_type(kind()).is_err());
    }
    let port = Arc::new(ContractPort {
        caps: complete,
        enabled: AtomicBool::new(true),
    });
    let mut r = ParticipantRegistry::default();
    r.register(port.clone()).unwrap();
    r.enable_persistent_type(kind()).unwrap();
    r.require_persistent("test.derived").unwrap();
    port.enabled.store(false, Ordering::SeqCst);
    assert!(r.require_persistent("test.derived").is_err());
    println!(
        "LIF_REGISTRY missing_capability_cases=7 unknown_type_denied=true physical_cleanup_claim=false"
    );
}
#[test]
fn old_public_commands_keep_all_artifacts_default_and_new_binary_intent_is_explicit() {
    let (_, _, sources) = inventory();
    let c = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: sources.clone(),
            purpose: "contract-only".into(),
        },
        targets: sources,
        artifacts: LifecycleArtifacts::BinaryOnly,
    };
    let mut old = serde_json::to_value(&c).unwrap();
    old.as_object_mut().unwrap().remove("artifacts");
    let old: LifecycleCommand = serde_json::from_value(old).unwrap();
    assert_eq!(old.artifacts, LifecycleArtifacts::AllArtifacts);
    assert_eq!(serde_json::to_value(c).unwrap()["artifacts"], "binary_only");
}
