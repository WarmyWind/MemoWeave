#![cfg(windows)]
//! Policy-only contracts use inert configurations; they never invoke a model.
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_model_gateway::llm_settings::*;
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
fn policy(root: &DesktopRoot) -> u64 {
    root.profile().policy().cache_stamp().unwrap().epochs.policy
}
fn llm(root: &DesktopRoot) -> LlmSettings {
    let DesktopView::LlmSettings { settings, .. } =
        ask(root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!()
    };
    settings
}
fn state(root: &DesktopRoot) -> bool {
    let DesktopView::ImportMemorySettings { enabled, .. } =
        ask(root, DesktopAction::GetImportMemorySettings {}).unwrap()
    else {
        panic!()
    };
    enabled
}
fn enable(root: &DesktopRoot, enabled: bool) -> Result<DesktopView, UiError> {
    ask(
        root,
        DesktopAction::SetImportMemorySettings {
            enabled,
            expected_policy: policy(root),
            expected_model_revision: llm(root).revision,
        },
    )
}
fn configure(root: &DesktopRoot, external: bool) {
    ask(
        root,
        DesktopAction::SaveLlmSettings {
            expected_revision: llm(root).revision,
            choice: LlmChoice {
                provider: LlmProvider::OpenaiCompatible,
                endpoint: if external {
                    "https://example.invalid/v1"
                } else {
                    "http://127.0.0.1:19319/v1"
                }
                .into(),
                model: "inert-permission-contract-model".into(),
                route: if external {
                    LlmRoute::ExternalHttps
                } else {
                    LlmRoute::Loopback
                },
                ..Default::default()
            },
            credential: if external {
                CredentialChange::Replace {
                    secret: "explicit-inert-contract-key-never-sent".into(),
                }
            } else {
                CredentialChange::Keep
            },
            secrets: None,
        },
    )
    .unwrap();
}
#[test]
fn automatic_consent_requires_memory_and_current_configuration_and_has_closed_ipc() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(!state(&root));
    assert!(enable(&root, true).is_err());
    configure(&root, false);
    assert!(enable(&root, true).is_err());
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let model = llm(&root);
    enable(&root, true).unwrap();
    assert!(state(&root));
    let mut choice = model.choice.unwrap();
    choice.model = "inert-new-model".into();
    ask(
        &root,
        DesktopAction::SaveLlmSettings {
            expected_revision: model.revision,
            choice,
            credential: CredentialChange::Keep,
            secrets: None,
        },
    )
    .unwrap();
    assert!(!state(&root));
    assert!(
        ask(
            &root,
            DesktopAction::SetImportMemorySettings {
                enabled: true,
                expected_policy: policy(&root),
                expected_model_revision: model.revision
            }
        )
        .is_err()
    );
    let forged = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"set_import_memory_settings","enabled":true,"expected_policy":policy(&root),"expected_model_revision":llm(&root).revision,"resources":["all"]}});
    assert!(serde_json::from_value::<IpcRequest>(forged).is_err());
}
#[test]
fn interactive_egress_and_automatic_background_consent_are_independent_and_survive_cold_open() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    configure(&root, true);
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: policy(&root),
            expected_model_revision: llm(&root).revision,
        },
    )
    .unwrap();
    assert!(!state(&root));
    enable(&root, true).unwrap();
    assert!(state(&root));
    ask(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: false,
            expected_policy: policy(&root),
            expected_model_revision: llm(&root).revision,
        },
    )
    .unwrap();
    assert!(state(&root));
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(state(&root));
    enable(&root, false).unwrap();
    assert!(!state(&root));
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    assert!(!state(&root));
}
