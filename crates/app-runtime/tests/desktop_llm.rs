#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::RunId;
use memoweave_model_gateway::{llm_settings::*, pi_probe::*};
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
fn choice() -> LlmChoice {
    LlmChoice {
        provider: LlmProvider::OpenaiCompatible,
        endpoint: "http://127.0.0.1:19301/v1".into(),
        model: "explicit-unconnected-test-model".into(),
        route: LlmRoute::Loopback,
        ..Default::default()
    }
}
#[test]
fn default_root_keeps_configuration_separate_from_memory_permissions_and_restores_only_masked_state()
 {
    let dir = tempfile::tempdir().unwrap();
    let canary = "explicit-root-llm-canary-not-a-real-key";
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let DesktopView::LlmSettings {
        settings,
        runtime_ready,
        probing,
    } = ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("wrong view")
    };
    assert!(settings.choice.is_none() && !runtime_ready && !probing);
    let request = DesktopAction::SaveLlmSettings {
        expected_revision: 1,
        choice: choice(),
        credential: CredentialChange::Replace {
            secret: canary.into(),
        },
        secrets: None,
    };
    assert!(!format!("{request:?}").contains(canary));
    let view = ask(&root, request).unwrap();
    assert!(!serde_json::to_string(&view).unwrap().contains(canary));
    let DesktopView::LlmConnectionProbe { result, .. } = ask(
        &root,
        DesktopAction::ProbeLlmConnection {
            expected_revision: 2,
        },
    )
    .unwrap() else {
        panic!("wrong view")
    };
    assert_eq!(result.code, Some(ProbeCode::RuntimeUnavailable));
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    let raw = std::fs::read(dir.path().join("llm-settings.aead")).unwrap();
    assert!(!raw.windows(canary.len()).any(|b| b == canary.as_bytes()));
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::LlmSettings { settings, .. } =
        ask(&cold, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("wrong view")
    };
    assert_eq!(settings.choice, Some(choice()));
    assert!(settings.has_credential);
    assert_eq!(settings.revision, 2);
    assert!(
        ask(
            &cold,
            DesktopAction::SaveLlmSettings {
                expected_revision: 1,
                choice: choice(),
                credential: CredentialChange::Clear,
                secrets: None,
            }
        )
        .is_err()
    );
    assert!(
        cold.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
}
#[test]
fn corrupt_llm_configuration_does_not_reset_credentials_or_prevent_the_core_reader_from_opening() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    ask(
        &root,
        DesktopAction::SaveLlmSettings {
            expected_revision: 1,
            choice: choice(),
            credential: CredentialChange::Clear,
            secrets: None,
        },
    )
    .unwrap();
    drop(root);
    let path = dir.path().join("llm-settings.aead");
    let mut bytes = std::fs::read(&path).unwrap();
    let i = bytes.len() - 1;
    bytes[i] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(ask(&root, DesktopAction::GetLlmSettings {}).is_err());
    let DesktopView::Status { status } = ask(&root, DesktopAction::GetStatus {}).unwrap() else {
        panic!("wrong view")
    };
    assert!(status.core_ready && !status.chat_ready && !status.memory_ready);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}
