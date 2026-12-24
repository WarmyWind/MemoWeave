use chrono::{TimeZone, Utc};
use memoweave_domain::{Epochs, GrantId, RunId};
use memoweave_policy::*;
use std::collections::BTreeSet;
fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap()
}
fn resource() -> Resource {
    Resource {
        channel: Channel::Window,
        id: "explicit-window-grant-42".into(),
    }
}
fn grant(permission: Permission) -> Grant {
    Grant {
        id: GrantId::new(),
        permission,
        resources: BTreeSet::from([resource()]),
        purposes: BTreeSet::from(["work".into()]),
        use_scope: UseScope::LongTerm,
        external_providers: BTreeSet::from(["codex-configured-provider".into()]),
        expires_at: None,
        revoked: false,
    }
}
fn query(stage: Stage) -> ScopeQuery {
    ScopeQuery {
        stage,
        resource: resource(),
        purpose: "work".into(),
        use_scope: UseScope::LongTerm,
        route: DataRoute::LocalProcess,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    }
}

#[test]
fn sixteen_independent_combinations_by_five_stages() {
    let permissions = [
        Permission::Perception,
        Permission::Memory,
        Permission::Execution,
        Permission::Cloud,
    ];
    let stages = [
        Stage::Capture,
        Stage::Persist,
        Stage::Parse,
        Stage::QueryDisplay,
        Stage::ExternalExecute,
    ];
    let mut checks = 0;
    for mask in 0..16 {
        let p = PolicySnapshot {
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            grants: permissions
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, x)| grant(*x))
                .collect(),
        };
        for stage in stages {
            let mut q = query(stage);
            if stage == Stage::ExternalExecute {
                q.route = DataRoute::External {
                    provider_id: "codex-configured-provider".into(),
                };
            }
            let expected = match stage {
                Stage::Capture => mask & 1 != 0,
                Stage::Persist | Stage::Parse | Stage::QueryDisplay => mask & 2 != 0,
                Stage::ExternalExecute => mask & 4 != 0 && mask & 8 != 0,
            };
            assert_eq!(
                p.decide(&q, now()).allowed,
                expected,
                "mask {mask}, stage {stage:?}"
            );
            checks += 1;
        }
    }
    assert_eq!(checks, 80);
}

#[test]
fn missing_expired_revoked_and_unknown_channels_deny_with_reasons() {
    for stage in [
        Stage::Capture,
        Stage::Persist,
        Stage::Parse,
        Stage::QueryDisplay,
        Stage::ExternalExecute,
    ] {
        let mut p = PolicySnapshot {
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            grants: vec![],
        };
        assert_eq!(
            p.decide(&query(stage), now()).reason,
            Some(Denial::MissingGrant)
        );
        let permission = if stage == Stage::Capture {
            Permission::Perception
        } else if stage == Stage::ExternalExecute {
            Permission::Execution
        } else {
            Permission::Memory
        };
        let mut g = grant(permission);
        g.expires_at = Some(now());
        p.grants = vec![g];
        assert_eq!(
            p.decide(&query(stage), now()).reason,
            Some(Denial::ExpiredGrant)
        );
        p.grants[0].expires_at = None;
        p.grants[0].revoked = true;
        assert_eq!(
            p.decide(&query(stage), now()).reason,
            Some(Denial::RevokedGrant)
        );
    }
    assert!(serde_json::from_str::<Channel>("\"unknown\"").is_err());
    let p = PolicySnapshot {
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        grants: vec![grant(Permission::Perception)],
    };
    let mut q = query(Stage::Capture);
    q.route = DataRoute::Unknown;
    assert_eq!(p.decide(&q, now()).reason, Some(Denial::UnknownRoute));
}

#[test]
fn window_grant_never_implies_four_file_paths() {
    let p = PolicySnapshot {
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        grants: vec![grant(Permission::Perception), grant(Permission::Memory)],
    };
    for path in [
        "C:/work/report.docx",
        "file:///C:/work/report.docx",
        "//server/share/report.docx",
        "C:/work/link/../secret.docx",
    ] {
        let mut q = query(Stage::Parse);
        q.resource = Resource {
            channel: Channel::File,
            id: path.into(),
        };
        assert!(!p.decide(&q, now()).allowed);
    }
}

#[test]
fn temporary_scope_epochs_purpose_and_provider_do_not_widen() {
    let run = RunId::new();
    let mut g = grant(Permission::Memory);
    g.use_scope = UseScope::RunOnly { run_id: run };
    let p = PolicySnapshot {
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        grants: vec![g],
    };
    let mut q = query(Stage::QueryDisplay);
    assert_eq!(p.decide(&q, now()).reason, Some(Denial::WrongRun));
    q.use_scope = UseScope::RunOnly { run_id: run };
    assert!(p.decide(&q, now()).allowed);
    q.epochs.policy = 2;
    assert_eq!(p.decide(&q, now()).reason, Some(Denial::StaleEpoch));
    q.epochs.policy = 1;
    q.purpose = "training".into();
    assert_eq!(p.decide(&q, now()).reason, Some(Denial::WrongPurpose));
    let p = PolicySnapshot {
        epochs: q.epochs.clone(),
        grants: vec![grant(Permission::Execution), grant(Permission::Cloud)],
    };
    let mut q = query(Stage::ExternalExecute);
    q.route = DataRoute::External {
        provider_id: "another-provider".into(),
    };
    assert_eq!(p.decide(&q, now()).reason, Some(Denial::WrongProvider));
}
