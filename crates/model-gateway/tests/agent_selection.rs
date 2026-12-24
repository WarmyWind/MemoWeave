use memoweave_model_gateway::agent_selection::*;
use memoweave_storage::ProfileKey;
fn document(path: &std::path::Path) -> memoweave_storage::ProtectedDocument {
    ProfileKey::from_bytes(uuid::Uuid::from_bytes([21; 16]), [19; 32])
        .protected_document(path.join("choice.aead"), "MDL-agent-selection-v1")
        .unwrap()
}
fn binding() -> CodexBinding {
    CodexBinding {
        executable: "C:\\Explicit Unicode 安装目录\\codex.exe".into(),
        executable_sha256: "1".repeat(64),
        harness_version: "0.169.0".into(),
        protocol_sha256: "2".repeat(64),
        configuration_sha256: "3".repeat(64),
        provider: "explicit-local-test".into(),
        model: "local-model".into(),
        reasoning: None,
    }
}
#[test]
fn choice_restores_exact_binding_and_stale_update_cannot_replace_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = AgentSelectionStore::open(document(dir.path())).unwrap();
    assert!(store.snapshot().unwrap().choice.is_pi());
    let choice = AgentChoice::Codex { binding: binding() };
    let saved = store.save(1, choice.clone()).unwrap();
    assert_eq!(saved.revision, 2);
    assert!(matches!(
        store.save(1, AgentChoice::BuiltinPi {}),
        Err(SelectionError::Changed)
    ));
    assert!(
        !std::fs::read(dir.path().join("choice.aead"))
            .unwrap()
            .windows(b"explicit-local-test".len())
            .any(|b| b == b"explicit-local-test")
    );
    drop(store);
    let cold = AgentSelectionStore::open(document(dir.path())).unwrap();
    assert_eq!(cold.snapshot().unwrap().choice, choice);
    assert!(cold.is_current(2));
    cold.save(2, AgentChoice::BuiltinPi {}).unwrap();
    assert!(!cold.is_current(2));
}
#[test]
fn invalid_program_version_hash_and_fields_preserve_previous_choice() {
    let dir = tempfile::tempdir().unwrap();
    let store = AgentSelectionStore::open(document(dir.path())).unwrap();
    for field in ["path", "hash", "version", "provider"] {
        let mut b = binding();
        match field {
            "path" => b.executable = "\\\\host\\share\\codex.exe".into(),
            "hash" => b.executable_sha256 = "invalid".into(),
            "version" => b.harness_version = "999.0.0".into(),
            _ => b.provider = "bad\nheader".into(),
        };
        assert!(store.save(1, AgentChoice::Codex { binding: b }).is_err());
    }
    assert_eq!(store.snapshot().unwrap().revision, 1);
    assert!(store.snapshot().unwrap().choice.is_pi());
    assert!(
        serde_json::from_value::<AgentChoice>(
            serde_json::json!({"backend":"builtin_pi","approved":true})
        )
        .is_err()
    );
}
#[test]
fn corrupt_choice_does_not_reset_to_a_different_agent() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("choice.aead"), b"corrupt").unwrap();
    assert!(AgentSelectionStore::open(document(dir.path())).is_err());
    assert_eq!(
        std::fs::read(dir.path().join("choice.aead")).unwrap(),
        b"corrupt"
    );
}
#[test]
fn agy_choice_persists_and_rejects_invalid_version() {
    let dir = tempfile::tempdir().unwrap();
    let store = AgentSelectionStore::open(document(dir.path())).unwrap();
    let mut b = binding();
    b.executable = "C:\\Program Files\\Antigravity\\agy.exe".into();
    b.harness_version = "0.169.0".into();
    b.provider = "antigravity".into();
    b.model = "gemini-4-neon-high".into();
    assert!(store.save(1, AgentChoice::Agy { binding: b.clone() }).is_err());
    b.harness_version = "1.5.29".into();
    let choice = AgentChoice::Agy { binding: b };
    let saved = store.save(1, choice.clone()).unwrap();
    assert_eq!(saved.revision, 2);
    drop(store);
    let cold = AgentSelectionStore::open(document(dir.path())).unwrap();
    assert_eq!(cold.snapshot().unwrap().choice, choice);
    assert_eq!(choice.harness_id(), Some("agy"));
}
#[test]
fn pi_and_hermes_choices_validate_extensions_reasoning_and_legacy_json() {
    let dir = tempfile::tempdir().unwrap();
    let store = AgentSelectionStore::open(document(dir.path())).unwrap();
    let mut pi = binding();
    pi.harness_version = "0.74.2".into();
    pi.provider = "google-ai-ultra".into();
    pi.model = "gemini-4-neon".into();
    pi.reasoning = Some("high".into());
    for ext in [".js", ".cmd", ".mjs", ".cjs", ".exe"] {
        pi.executable = format!("C:\\Users\\Administrator\\AppData\\Roaming\\npm\\cli{ext}");
        pi.validate_pi().unwrap();
    }
    pi.executable = "C:\\Users\\Administrator\\pi.bat".into();
    assert!(pi.validate_pi().is_err());
    pi.executable = "\\\\server\\share\\cli.js".into();
    assert!(pi.validate_pi().is_err());
    pi.executable = "C:\\Users\\Administrator\\cli.js".into();
    pi.reasoning = Some("invalid_level".into());
    assert!(pi.validate_pi().is_err());
    pi.reasoning = Some("xhigh".into());
    let pi_choice = AgentChoice::Pi { binding: pi };
    assert!(!pi_choice.is_pi());
    assert_eq!(pi_choice.harness_id(), Some("pi"));
    store.save(1, pi_choice.clone()).unwrap();
    assert_eq!(store.snapshot().unwrap().choice, pi_choice);

    let mut hermes = binding();
    hermes.harness_version = "1.0.2".into();
    hermes.provider = "google-ai-ultra".into();
    hermes.model = "gemini-4-neon".into();
    hermes.executable = "C:\\hermes\\cli.js".into();
    assert!(hermes.validate_hermes().is_err());
    hermes.executable = "C:\\hermes\\hermes.exe".into();
    hermes.reasoning = Some("low".into());
    let h_choice = AgentChoice::Hermes { binding: hermes };
    assert_eq!(h_choice.harness_id(), Some("hermes"));
    store.save(2, h_choice.clone()).unwrap();
    drop(store);
    let cold = AgentSelectionStore::open(document(dir.path())).unwrap();
    assert_eq!(cold.snapshot().unwrap().choice, h_choice);

    let legacy = serde_json::json!({
        "backend": "codex",
        "binding": {
            "executable": "C:\\codex.exe",
            "executable_sha256": "1".repeat(64),
            "harness_version": "0.169.0",
            "protocol_sha256": "2".repeat(64),
            "configuration_sha256": "3".repeat(64),
            "provider": "openai",
            "model": "gpt-6.1-sol"
        }
    });
    let parsed: AgentChoice = serde_json::from_value(legacy).unwrap();
    assert_eq!(parsed.external_binding().unwrap().1.reasoning, None);
}
