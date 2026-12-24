#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        },
    )
}
fn owner(root: &DesktopRoot) -> OwnerProfile {
    let DesktopView::OwnerProfile { profile } =
        ask(root, DesktopAction::GetOwnerProfile {}).unwrap()
    else {
        panic!()
    };
    profile
}
fn memory(root: &DesktopRoot, enabled: bool) {
    let policy = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy: policy,
        },
    )
    .unwrap();
}
#[test]
fn native_owner_is_explicit_stable_revisioned_cold_readable_and_hidden_with_memory_off() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let identity = root.profile().identity().owner;
    let initial = owner(&root);
    assert!(!initial.editable && initial.display_name.is_none() && initial.revision.is_none());
    assert!(
        ask(
            &root,
            DesktopAction::SetOwnerProfile {
                display_name: "评测使用者".into(),
                expected_revision: None,
                expected_policy: initial.policy_revision
            }
        )
        .is_err()
    );
    memory(&root, true);
    let empty = owner(&root);
    assert!(empty.editable && empty.display_name.is_none());
    let grants = root.profile().policy().snapshot().unwrap().grants;
    ask(
        &root,
        DesktopAction::SetOwnerProfile {
            display_name: "  评测使用者  ".into(),
            expected_revision: None,
            expected_policy: empty.policy_revision,
        },
    )
    .unwrap();
    let saved = owner(&root);
    assert_eq!(saved.display_name.as_deref(), Some("评测使用者"));
    let first = saved.revision.unwrap();
    assert_eq!(first.entity_id, identity);
    assert_eq!(first.number, 1);
    assert_eq!(
        serde_json::to_value(grants).unwrap(),
        serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap()
    );
    assert!(
        ask(
            &root,
            DesktopAction::SetOwnerProfile {
                display_name: "覆盖已有值".into(),
                expected_revision: None,
                expected_policy: saved.policy_revision
            }
        )
        .is_err()
    );
    memory(&root, false);
    let hidden = owner(&root);
    assert!(!hidden.editable && hidden.display_name.is_none() && hidden.revision.is_none());
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(cold.profile().identity().owner, identity);
    assert!(owner(&cold).display_name.is_none());
    memory(&cold, true);
    let restored = owner(&cold);
    assert_eq!(restored.display_name.as_deref(), Some("评测使用者"));
    assert_eq!(restored.revision.as_ref(), Some(&first));
    ask(
        &cold,
        DesktopAction::SetOwnerProfile {
            display_name: "评测同事🧵".into(),
            expected_revision: Some(first.clone()),
            expected_policy: restored.policy_revision,
        },
    )
    .unwrap();
    let renamed = owner(&cold);
    assert_eq!(renamed.display_name.as_deref(), Some("评测同事🧵"));
    assert_eq!(renamed.revision.unwrap().number, 2);
    assert!(
        ask(
            &cold,
            DesktopAction::SetOwnerProfile {
                display_name: "旧版本覆盖".into(),
                expected_revision: Some(first),
                expected_policy: restored.policy_revision
            }
        )
        .is_err()
    );
    assert_eq!(owner(&cold).display_name.as_deref(), Some("评测同事🧵"));
}
#[test]
fn owner_request_cannot_choose_other_identity_role_scope_or_old_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    memory(&root, true);
    let state = owner(&root);
    for name in [
        String::new(),
        " \t".into(),
        "控制\n字符".into(),
        "🧵".repeat(81),
    ] {
        assert!(
            ask(
                &root,
                DesktopAction::SetOwnerProfile {
                    display_name: name,
                    expected_revision: None,
                    expected_policy: state.policy_revision
                }
            )
            .is_err()
        );
    }
    assert!(
        ask(
            &root,
            DesktopAction::SetOwnerProfile {
                display_name: "旧授权".into(),
                expected_revision: None,
                expected_policy: state.policy_revision - 1
            }
        )
        .is_err()
    );
    let other = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    assert!(
        ask(
            &root,
            DesktopAction::SetOwnerProfile {
                display_name: "别人的姓名".into(),
                expected_revision: Some(other),
                expected_policy: state.policy_revision
            }
        )
        .is_err()
    );
    for extra in ["entity_id", "kind", "scope_project", "speaker", "grant"] {
        let mut v = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"set_owner_profile","display_name":"封闭请求","expected_revision":null,"expected_policy":state.policy_revision}});
        v["action"][extra] = "untrusted".into();
        assert!(serde_json::from_value::<IpcRequest>(v).is_err());
    }
    assert!(owner(&root).display_name.is_none());
}
