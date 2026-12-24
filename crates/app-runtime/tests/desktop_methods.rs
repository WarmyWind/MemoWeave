#![cfg(windows)]

use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::{JobId, RunId};

#[path = "cases/desktop_method_fx.rs"]
mod fx;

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

fn changed(result: DesktopView) -> (BuiltinMethodEntry, u64) {
    let DesktopView::BuiltinMethodChanged {
        method,
        policy_revision,
    } = result
    else {
        panic!("expected an exact method change receipt");
    };
    (*method, policy_revision)
}

#[test]
fn native_method_library_registers_reviews_and_disables_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::BuiltinMethodLibrary {
        methods,
        memory_enabled,
        policy_revision,
        ..
    } = ask(&root, DesktopAction::GetBuiltinMethods { after: None }).unwrap()
    else {
        panic!("expected a method library");
    };
    assert!(!memory_enabled && methods.is_empty());
    let operation = JobId::new();
    let definition = BuiltinMethodDefinition {
        title: "阶段资料核对".into(),
        purpose: "本次材料准备".into(),
        project: None,
        audience: None,
        parameters: vec![BuiltinMethodParameter {
            key: "project".into(),
            label: "本次项目".into(),
            value_type: "entity".into(),
            required: true,
        }],
        steps: vec![BuiltinMethodStep {
            instruction: "核对项目 ${project} 的本期资料".into(),
            verification: "逐一对照原文".into(),
        }],
        prerequisites: vec!["确认本期资料已到齐".into()],
        exceptions: vec![BuiltinMethodException {
            condition: "原表缺失".into(),
            response: "等补齐后再生成".into(),
        }],
        versions: vec![],
    };
    let save = |expected_policy| DesktopAction::SaveBuiltinMethod {
        operation,
        expected: None,
        expected_policy,
        definition: Box::new(definition.clone()),
    };
    assert!(ask(&root, save(policy_revision)).is_err());
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy_revision,
        },
    )
    .unwrap();
    let policy = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    let (pending, pending_policy) = changed(ask(&root, save(policy)).unwrap());
    assert_eq!(pending.state, "awaiting_review");
    assert_eq!(pending.revision.number, 1);
    let (replay, _) = changed(ask(&root, save(policy)).unwrap());
    assert_eq!(replay.revision, pending.revision);
    let (confirmed, _) = changed(
        ask(
            &root,
            DesktopAction::ReviewBuiltinMethod {
                expected: pending.revision.clone(),
                expected_policy: pending_policy,
                review: BuiltinMethodReview::Confirm,
            },
        )
        .unwrap(),
    );
    assert_eq!(confirmed.state, "confirmed");
    assert_eq!(confirmed.revision.number, 2);
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::BuiltinMethodLibrary {
        methods,
        policy_revision,
        ..
    } = ask(&root, DesktopAction::GetBuiltinMethods { after: None }).unwrap()
    else {
        panic!("expected the reopened library");
    };
    assert_eq!(methods.len(), 1);
    assert_eq!(methods[0].revision, confirmed.revision);
    assert_eq!(methods[0].state, "confirmed");
    assert_eq!(methods[0].definition.title, definition.title);
    assert!(
        ask(
            &root,
            DesktopAction::ReviewBuiltinMethod {
                expected: pending.revision,
                expected_policy: policy_revision,
                review: BuiltinMethodReview::Confirm,
            }
        )
        .is_err()
    );
    let (disabled, _) = changed(
        ask(
            &root,
            DesktopAction::ReviewBuiltinMethod {
                expected: confirmed.revision,
                expected_policy: policy_revision,
                review: BuiltinMethodReview::Disable,
            },
        )
        .unwrap(),
    );
    assert_eq!(disabled.state, "disabled");
    assert_eq!(disabled.revision.number, 3);
}
