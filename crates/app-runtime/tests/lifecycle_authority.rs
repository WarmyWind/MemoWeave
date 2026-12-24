use memoweave_app_runtime::lifecycle_authority::*;
use memoweave_domain::{ports::*, *};
use memoweave_lifecycle::*;
use memoweave_policy::UseScope;
use std::sync::{Arc, Mutex};
fn inventory() -> ScopeInventory {
    ScopeInventory {
        revision: 1,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        sources: vec![SourceMembership {
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            use_scope: Some(UseScope::LongTerm),
            canonical_group: "controlled-group".into(),
            event_ids: vec![],
        }],
        copies: vec![],
    }
}
#[test]
fn root_approval_binds_exact_preview_action_artifact_and_scope_and_never_survives_new_policy() {
    let i = inventory();
    let p = i
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: i.sources[0].source.clone(),
            },
        )
        .unwrap();
    let current = Arc::new(Mutex::new(Some(i.epochs.clone())));
    let stamp = current.clone();
    let book = RootLifecycleAuthority::new(
        Arc::new(move || stamp.lock().unwrap().clone()),
        Arc::new(|_| false),
    );
    let s = book.approve(&p, LifecycleAction::Delete).unwrap();
    assert!(book.approves_preview(&p, &s));
    let c = LifecycleCommand {
        operation_id: p.operation_id,
        action: LifecycleAction::Delete,
        scope: s.clone(),
        targets: p.targets.clone(),
        artifacts: p.artifacts.clone(),
    };
    assert!(book.allows(&c));
    let mut wrong = p.clone();
    wrong.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(!book.approves_preview(&wrong, &s));
    wrong = p.clone();
    wrong.inventory_revision += 1;
    assert!(!book.approves_preview(&wrong, &s));
    let mut bad = c.clone();
    bad.action = LifecycleAction::Export;
    assert!(!book.allows(&bad));
    bad = c.clone();
    bad.scope.allowed_sources.clear();
    assert!(!book.allows(&bad));
    bad = c.clone();
    bad.targets.clear();
    assert!(!book.allows(&bad));
    bad = c.clone();
    bad.operation_id = RunId::new();
    assert!(!book.allows(&bad));
    bad = c.clone();
    bad.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(!book.allows(&bad));
    *current.lock().unwrap() = Some(Epochs {
        policy: 1,
        deletion: 2,
    });
    assert!(book.approves_preview(&p, &s));
    assert!(!book.allows(&c));
    *current.lock().unwrap() = Some(Epochs {
        policy: 1,
        deletion: 3,
    });
    assert!(!book.approves_preview(&p, &s));
    *current.lock().unwrap() = Some(Epochs {
        policy: 2,
        deletion: 1,
    });
    assert!(!book.allows(&c));
    assert!(!book.approves_preview(&p, &s));
    assert!(book.approve(&p, LifecycleAction::Delete).is_err());
    *current.lock().unwrap() = None;
    assert!(!book.allows(&c));
    let cold = RootLifecycleAuthority::new(
        Arc::new(|| {
            Some(Epochs {
                policy: 1,
                deletion: 1,
            })
        }),
        Arc::new(|_| false),
    );
    assert!(!cold.allows(&c));
}
#[test]
fn exclude_approval_cannot_authorize_delete_and_approval_capacity_is_bounded() {
    let i = inventory();
    let p = i
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: i.sources[0].source.clone(),
            },
        )
        .unwrap();
    let book = RootLifecycleAuthority::new(
        Arc::new(|| {
            Some(Epochs {
                policy: 1,
                deletion: 1,
            })
        }),
        Arc::new(|_| false),
    );
    let s = book.approve(&p, LifecycleAction::Exclude).unwrap();
    assert!(!book.approves_preview(&p, &s));
    for _ in 1..64 {
        book.approve(&p, LifecycleAction::Delete).unwrap();
    }
    assert!(book.approve(&p, LifecycleAction::Delete).is_err());
}
