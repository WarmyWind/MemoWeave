#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::RunId;

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(root, "main", "tauri://localhost", &IpcRequest { schema_version: 1, request_id: RunId::new(), action })
}
fn progress(root: &DesktopRoot) -> OnboardingProgress {
    let DesktopView::OnboardingProgress { progress } = ask(root, DesktopAction::GetOnboardingProgress {}).unwrap() else { panic!("progress") };
    progress
}
fn assert_no_grants(root: &DesktopRoot) {
    let DesktopView::MemorySettings { settings } = ask(root, DesktopAction::GetMemorySettings {}).unwrap() else { panic!("settings") };
    assert!(!settings.enabled);
    let DesktopView::LlmSettings { settings, .. } = ask(root, DesktopAction::GetLlmSettings {}).unwrap() else { panic!("model") };
    assert!(settings.choice.is_none() && !settings.has_credential);
    let DesktopView::AgentSettings { settings } = ask(root, DesktopAction::GetAgentSettings {}).unwrap() else { panic!("agent") };
    assert!(!settings.enabled && !settings.background_enabled);
    let DesktopView::Status { status } = ask(root, DesktopAction::GetStatus {}).unwrap() else { panic!("status") };
    assert!(status.sources.iter().all(|s| s.state == Readiness::NotReady));
}

#[test]
fn skip_and_partial_progress_survive_cold_reopen_without_memory_or_model_side_effects() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let p = progress(&root);
    assert_eq!(p.revision, 1);
    assert_eq!(p.step, None);
    ask(&root, DesktopAction::SaveOnboardingProgress { expected_revision: p.revision, step: Some(1),
        steps: [OnboardingStepState::Read, OnboardingStepState::Pending, OnboardingStepState::Pending, OnboardingStepState::Pending], dismissed: false }).unwrap();
    assert_no_grants(&root);
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    let saved = progress(&root);
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(progress(&root), saved);
    ask(&root, DesktopAction::SaveOnboardingProgress { expected_revision: saved.revision, step: Some(1),
        steps: [OnboardingStepState::Read, OnboardingStepState::Skipped, OnboardingStepState::Skipped, OnboardingStepState::Skipped], dismissed: true }).unwrap();
    let skipped = progress(&root);
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(progress(&root), skipped);
    assert_no_grants(&root);
}

#[test]
fn stale_or_forged_progress_cannot_overwrite_newer_state_or_change_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let states = [OnboardingStepState::Skipped; 4];
    ask(&root, DesktopAction::SaveOnboardingProgress { expected_revision: 1, step: Some(0), steps: states, dismissed: true }).unwrap();
    let bytes = std::fs::read(dir.path().join("onboarding.aead")).unwrap();
    assert_eq!(ask(&root, DesktopAction::SaveOnboardingProgress { expected_revision: 1, step: Some(2), steps: states, dismissed: false }).unwrap_err().code, "onboarding_changed");
    assert_eq!(ask(&root, DesktopAction::SaveOnboardingProgress { expected_revision: 2, step: Some(4), steps: states, dismissed: false }).unwrap_err().code, "invalid_request");
    for action in [
        serde_json::json!({"kind":"save_onboarding_progress","expected_revision":2,"step":0,"steps":["read","read","read"],"dismissed":false}),
        serde_json::json!({"kind":"save_onboarding_progress","expected_revision":2,"step":0,"steps":["read","read","read","read"],"dismissed":false,"enable_capture":true}),
    ] { assert!(serde_json::from_value::<DesktopAction>(action).is_err()); }
    assert_eq!(std::fs::read(dir.path().join("onboarding.aead")).unwrap(), bytes);
    assert_no_grants(&root);
}

#[test]
fn onboarding_progress_is_profile_bound_and_corruption_keeps_the_reader_available() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(a.path(), None).unwrap();
    ask(&root, DesktopAction::SaveOnboardingProgress { expected_revision: 1, step: Some(3), steps: [OnboardingStepState::Read; 4], dismissed: true }).unwrap();
    let encrypted = std::fs::read(a.path().join("onboarding.aead")).unwrap();
    assert!(encrypted.starts_with(b"MWDOC01\0"));
    drop(root);
    let other = DesktopRoot::open(b.path(), None).unwrap();
    assert_eq!(progress(&other).steps, [OnboardingStepState::Pending; 4]);
    drop(other);
    std::fs::write(b.path().join("onboarding.aead"), &encrypted).unwrap();
    let other = DesktopRoot::open(b.path(), None).unwrap();
    assert_eq!(ask(&other, DesktopAction::GetOnboardingProgress {}).unwrap_err().code, "onboarding_unavailable");
    assert_no_grants(&other);
    assert_eq!(std::fs::read(b.path().join("onboarding.aead")).unwrap(), encrypted);
}
